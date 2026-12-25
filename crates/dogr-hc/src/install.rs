//! Finding herdr-core (`hc`) on this computer, and installing it with the official installer when it is missing.
//!
//! Dogr runs its terminals through `hc`. A computer that has never had herdr-core cannot show anything, so the window
//! offers to install it: [`Installer::run`] downloads the official script (the one the herdr-core README gives:
//! `curl -fsSL https://releases.herdr.dev/core/install.sh | sh`) and runs it, then checks that `hc` is where the script
//! says it puts it. The script installs into the person's home folder (`~/.local/bin`) and asks for no password.
//!
//! The download and the run are two steps on purpose: with `curl ... | sh` a failed download hands an empty script to
//! the shell, which ends with success, so the failure would go unnoticed.
//!
//! Only macOS and Linux install herdr-core by themselves. On Windows the window shows the PowerShell line to run by
//! hand ([`command_line`]); [`can_run_here`] tells which.
//!
//! The same steps install dogr-backend (`dgrn`) for the add panel: [`Installer::official_dgrn`] differs only in the
//! script, the folder variable and which program the check looks for. dogr-backend has a PowerShell installer too
//! (`install.ps1`, into `%LOCALAPPDATA%\Programs\dogr-backend`), so it installs on Windows as well
//! ([`can_install_dgrn_here`], [`ScriptShell`]); the PowerShell run was written against the script's text and has not
//! been run on a real Windows computer (see `docs/design.md`).
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The official installer script of macOS and Linux.
pub const SCRIPT_URL: &str = "https://releases.herdr.dev/core/install.sh";

/// What a person runs in a terminal to install herdr-core on macOS and Linux (the herdr-core README's line).
pub const SHELL_LINE: &str = "curl -fsSL https://releases.herdr.dev/core/install.sh | sh";

/// What a person runs in PowerShell to install herdr-core on Windows (the herdr-core README's line).
pub const POWERSHELL_LINE: &str =
    "powershell -c \"irm https://releases.herdr.dev/core/install.ps1 | iex\"";

/// The installer script of dogr-backend (the line of its README); the release service can be named by `DGRN_RELEASES_URL`,
/// see [`dgrn_script_url`].
pub const DGRN_SCRIPT_URL: &str =
    "https://github.com/mithyer/dogr-backend/releases/latest/download/install.sh";

/// What a person runs in a terminal to install dogr-backend on macOS and Linux (the line of its README).
pub const DGRN_SHELL_LINE: &str =
    "curl -fsSL https://github.com/mithyer/dogr-backend/releases/latest/download/install.sh | sh";

/// The installer script of dogr-backend for Windows (PowerShell), published next to the shell one.
pub const DGRN_PS_SCRIPT_URL: &str =
    "https://github.com/mithyer/dogr-backend/releases/latest/download/install.ps1";

/// What a person runs in PowerShell to install dogr-backend on Windows (the same form as herdr-core's line).
pub const DGRN_POWERSHELL_LINE: &str = "powershell -c \"irm https://github.com/mithyer/dogr-backend/releases/latest/download/install.ps1 | iex\"";

/// How long the download of the script may take (curl's own limit, `--max-time`).
pub const DOWNLOAD_SECONDS: u64 = 120;

/// How long the script may run before it is ended (it downloads a program of some megabytes).
pub const RUN_LIMIT: Duration = Duration::from_secs(600);

/// How many last lines of what a failed step printed are kept for the person to read.
const TAIL_LINES: usize = 8;

/// How long a kept line may be (a longer one is cut), so a page never has to show a wall of text.
const TAIL_WIDTH: usize = 300;

/// Why the installation did not finish.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallError {
    /// This system has no automatic installation (Windows): the person runs [`command_line`] by hand.
    Unsupported,
    /// A program the installer needs (`curl`, `tar`) is not on this computer; the name is given.
    MissingTool(&'static str),
    /// The script could not be downloaded (no network, a blocked address); what curl said, the last lines.
    Download(String),
    /// The script ran and failed, or took longer than [`RUN_LIMIT`]; what it printed, the last lines.
    Script(String),
    /// The script ended well but `hc` is not where it should be, or it does not run as herdr-core.
    NotFound,
}

/// The line a person can run by hand to install herdr-core on this system.
///
/// # Returns
/// [`POWERSHELL_LINE`] on Windows and [`SHELL_LINE`] elsewhere.
// TEST:install::tests[the_line_to_copy_fits_the_system]
pub fn command_line() -> &'static str {
    // One line on purpose: the only difference between the systems here is which official line is shown.
    if cfg!(windows) {
        POWERSHELL_LINE
    } else {
        SHELL_LINE
    }
}

/// Whether the window can run the installation itself on this system.
///
/// # Returns
/// `true` on macOS and Linux, `false` on Windows (the script there is for PowerShell and is left to the person).
pub fn can_run_here() -> bool {
    cfg!(unix)
}

/// Whether the window can run the installation of dogr-backend itself on this system.
///
/// # Returns
/// `true` on macOS, Linux and Windows (each has an installer script: `install.sh`, or `install.ps1` for PowerShell).
// TEST:install::tests[a_powershell_installer_runs_only_on_windows]
pub fn can_install_dgrn_here() -> bool {
    cfg!(unix) || cfg!(windows)
}

/// The interpreter that runs a downloaded installer script, which also decides the script's file, folder and names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScriptShell {
    /// `sh`, for `install.sh` (macOS and Linux).
    Sh,
    /// Windows PowerShell, for `install.ps1`.
    PowerShell,
}

impl ScriptShell {
    /// The interpreter of the system the app runs on.
    ///
    /// # Returns
    /// [`ScriptShell::PowerShell`] on Windows, [`ScriptShell::Sh`] elsewhere.
    pub fn here() -> Self {
        if cfg!(windows) {
            ScriptShell::PowerShell
        } else {
            ScriptShell::Sh
        }
    }

    /// Whether this interpreter exists on the system the app runs on (a PowerShell script is never run by `sh`, nor the
    /// other way round).
    fn runs_here(self) -> bool {
        match self {
            ScriptShell::Sh => cfg!(unix),
            ScriptShell::PowerShell => cfg!(windows),
        }
    }

    /// The name the downloaded script is saved under.
    fn file_name(self) -> &'static str {
        match self {
            ScriptShell::Sh => "install.sh",
            ScriptShell::PowerShell => "install.ps1",
        }
    }
}

/// Finds a program on the search path, with the usual program folders added the way the app does at start
/// (`dogr_platform::path::completed`).
///
/// # Parameters
/// - `name`: the file name, such as `hc` or `curl`.
/// - `path`: the search path (`PATH`), or `None` when it is not set.
/// - `home`: the person's home folder, or `None`.
/// - `is_dir`: tells whether a folder exists (a parameter so a test needs no real folders).
/// - `is_file`: tells whether a file exists.
///
/// # Returns
/// The path of the first match, or `None`.
// TEST:install::tests[a_program_is_found_in_the_path_or_the_usual_folders]
pub fn find_program(
    name: &str,
    path: Option<&OsString>,
    home: Option<&Path>,
    is_dir: &dyn Fn(&Path) -> bool,
    is_file: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let full = dogr_platform::path::completed(path, home, is_dir).or_else(|| path.cloned())?;
    std::env::split_paths(&full)
        .map(|folder| folder.join(name))
        .find(|candidate| is_file(candidate))
}

/// Finds `name` on this computer, as the app would run it by bare name. The system's program suffix is added (`curl`
/// is `curl.exe` on Windows), so a search for a tool works on every system.
///
/// # Parameters
/// - `name`: the file name.
///
/// # Returns
/// The path, or `None`.
fn find_here(name: &str) -> Option<PathBuf> {
    let name = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|h| !h.is_empty())
        .map(PathBuf::from);
    find_program(
        &name,
        std::env::var_os("PATH").as_ref(),
        home.as_deref(),
        &|p| p.is_dir(),
        &|p| p.is_file(),
    )
}

/// The last lines of what a program printed, each cut to a readable width.
///
/// # Parameters
/// - `text`: everything it printed.
///
/// # Returns
/// At most [`TAIL_LINES`] non-empty lines, joined by line breaks; an empty text gives an empty text.
// TEST:install::tests[the_tail_keeps_the_last_lines_and_cuts_long_ones]
pub fn tail(text: &str) -> String {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let from = lines.len().saturating_sub(TAIL_LINES);
    lines[from..]
        .iter()
        .map(|line| match line.char_indices().nth(TAIL_WIDTH) {
            Some((at, _)) => format!("{}…", &line[..at]),
            None => (*line).to_owned(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The folder an official script installs into.
///
/// # Parameters
/// - `home`: the person's home folder.
/// - `chosen`: the value of the variable that names the folder (`HC_INSTALL_DIR` for herdr-core, `DGRN_INSTALL_DIR` for
///   dogr-backend) in the environment, when it is set.
///
/// # Returns
/// `chosen` when it is not empty, else `~/.local/bin` (the script's own default).
// TEST:install::tests[the_script_installs_where_its_own_default_or_the_environment_says]
pub fn install_dir(home: &Path, chosen: Option<OsString>) -> PathBuf {
    match chosen.filter(|c| !c.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => home.join(".local").join("bin"),
    }
}

/// The folder the dogr-backend installer puts its program into.
///
/// # Parameters
/// - `home`: the person's home folder.
/// - `chosen`: the value of `DGRN_INSTALL_DIR` in the environment, when it is set.
/// - `local_app_data`: the value of `LOCALAPPDATA` in the environment, when it is set (only the PowerShell script uses it).
/// - `shell`: which script runs.
///
/// # Returns
/// `chosen` when it is not empty; else `~/.local/bin` for `install.sh`, and `%LOCALAPPDATA%\Programs\dogr-backend` for
/// `install.ps1` (`<home>\AppData\Local` stands in when `LOCALAPPDATA` is missing).
// TEST:install::tests[the_windows_script_installs_into_local_app_data_unless_the_environment_says]
pub fn dgrn_install_dir(
    home: &Path,
    chosen: Option<OsString>,
    local_app_data: Option<OsString>,
    shell: ScriptShell,
) -> PathBuf {
    match shell {
        ScriptShell::Sh => install_dir(home, chosen),
        ScriptShell::PowerShell => match chosen.filter(|c| !c.is_empty()) {
            Some(dir) => PathBuf::from(dir),
            None => local_app_data
                .filter(|l| !l.is_empty())
                .map_or_else(|| home.join("AppData").join("Local"), PathBuf::from)
                .join("Programs")
                .join("dogr-backend"),
        },
    }
}

/// The address of the dogr-backend installer script.
///
/// The script follows `DGRN_RELEASES_URL` for what it downloads, so the script itself is taken from the same service:
/// a person who names another release service gets that service's script.
///
/// # Parameters
/// - `releases`: the value of `DGRN_RELEASES_URL` in the environment, when it is set.
/// - `shell`: which script is wanted (`install.sh` or `install.ps1`).
///
/// # Returns
/// `<releases>/latest/download/<script>` for a non-empty value, else [`DGRN_SCRIPT_URL`] or [`DGRN_PS_SCRIPT_URL`].
// TEST:install::tests[the_dogr_backend_script_comes_from_the_release_service_that_is_named]
pub fn dgrn_script_url(releases: Option<OsString>, shell: ScriptShell) -> String {
    let chosen = releases
        .map(|r| r.to_string_lossy().trim().trim_end_matches('/').to_owned())
        .filter(|r| !r.is_empty());
    match (chosen, shell) {
        (Some(base), shell) => format!("{base}/latest/download/{}", shell.file_name()),
        (None, ScriptShell::Sh) => DGRN_SCRIPT_URL.to_owned(),
        (None, ScriptShell::PowerShell) => DGRN_PS_SCRIPT_URL.to_owned(),
    }
}

/// How to run the installation: where the script comes from, the environment it gets, and where it puts the program.
#[derive(Clone, Debug)]
pub struct Installer {
    /// Where the script is downloaded from (a `file://` address in tests).
    pub script_url: String,
    /// Variables set for the script on top of ours (`HC_INSTALL_DIR` in tests).
    pub env: Vec<(OsString, OsString)>,
    /// The folder the script puts its program into; the check at the end looks there.
    pub bin_dir: PathBuf,
    /// The file names the script may leave in `bin_dir`, the first that is there and runs is taken (`hc` and `herdr-core`,
    /// or `dogr-backend` and `dgrn`).
    pub programs: &'static [&'static str],
    /// How long the script may run.
    pub run_limit: Duration,
    /// The interpreter that runs the script (`sh`, or PowerShell for a Windows script).
    pub shell: ScriptShell,
    /// Tells whether an installed program really is herdr-core (it answers `--version` with `hc ...`); a test gives a
    /// check that needs no real program.
    pub verify: fn(&Path) -> bool,
}

/// The real check: the program runs and says it is herdr-core ([`crate::core_bin::version`]).
fn runs_as_core(bin: &Path) -> bool {
    crate::core_bin::version(bin).is_some()
}

/// The real check for dogr-backend: the program runs and says it is one ([`crate::dgrn_bin::version`]).
fn runs_as_dgrn(bin: &Path) -> bool {
    crate::dgrn_bin::version(bin).is_some()
}

impl Installer {
    /// The installation the window offers: the official script, into `~/.local/bin` of the person (or the folder
    /// `HC_INSTALL_DIR` names, which the script follows too).
    ///
    /// # Parameters
    /// - `home`: the person's home folder.
    pub fn official(home: &Path) -> Self {
        Installer {
            script_url: SCRIPT_URL.to_owned(),
            env: Vec::new(),
            bin_dir: install_dir(home, std::env::var_os("HC_INSTALL_DIR")),
            programs: &["hc", "herdr-core"],
            run_limit: RUN_LIMIT,
            shell: ScriptShell::Sh,
            verify: runs_as_core,
        }
    }

    /// The installation of dogr-backend that the add panel offers: its official script (from the release service
    /// `DGRN_RELEASES_URL` names, else GitHub), into `~/.local/bin` of the person (or the folder `DGRN_INSTALL_DIR` names,
    /// which the script follows too). The script adds no password question and starts no core.
    ///
    /// # Parameters
    /// - `home`: the person's home folder.
    // TEST:install::tests[the_dogr_backend_installer_looks_for_its_own_program]
    pub fn official_dgrn(home: &Path) -> Self {
        Self::official_dgrn_with(home, ScriptShell::here())
    }

    /// The installation of dogr-backend for a chosen interpreter: [`Installer::official_dgrn`] takes the one of this
    /// system, a test names the other one to see what it would do.
    ///
    /// # Parameters
    /// - `home`: the person's home folder.
    /// - `shell`: which script runs. PowerShell leaves `dogr-backend.exe` and `dgrn.exe` into
    ///   `%LOCALAPPDATA%\Programs\dogr-backend`.
    // TEST:install::tests[the_dogr_backend_installer_looks_for_its_own_program]
    pub fn official_dgrn_with(home: &Path, shell: ScriptShell) -> Self {
        Installer {
            script_url: dgrn_script_url(std::env::var_os("DGRN_RELEASES_URL"), shell),
            env: Vec::new(),
            bin_dir: dgrn_install_dir(
                home,
                std::env::var_os("DGRN_INSTALL_DIR"),
                std::env::var_os("LOCALAPPDATA"),
                shell,
            ),
            programs: match shell {
                ScriptShell::Sh => &["dogr-backend", "dgrn"],
                ScriptShell::PowerShell => &["dogr-backend.exe", "dgrn.exe"],
            },
            run_limit: RUN_LIMIT,
            shell,
            verify: runs_as_dgrn,
        }
    }

    /// The line a person runs in a terminal to do by hand what [`Installer::run`] does: the same script address, so a
    /// person who named another release service sees the line that matches.
    ///
    /// # Returns
    /// `curl -fsSL <script address> | sh`, or for a PowerShell script `powershell -c "irm <script address> | iex"`.
    // TEST:install::tests[the_dogr_backend_script_comes_from_the_release_service_that_is_named]
    pub fn shell_line(&self) -> String {
        match self.shell {
            ScriptShell::Sh => format!("curl -fsSL {} | sh", self.script_url),
            ScriptShell::PowerShell => {
                format!("powershell -c \"irm {} | iex\"", self.script_url)
            }
        }
    }

    /// Downloads the script, runs it, and checks the result. It blocks until it ends: call it off the window's thread.
    ///
    /// # Returns
    /// The path of the installed program (`hc` or `dogr-backend`), or why it did not work.
    // TEST:install::tests[a_script_that_installs_is_run_and_checked, a_script_that_fails_says_what_it_printed, a_download_that_fails_is_told_apart, an_installer_that_leaves_no_hc_is_told_apart]
    pub fn run(&self) -> Result<PathBuf, InstallError> {
        // A one-line gate: a shell script needs `sh`, a PowerShell script needs Windows.
        if !self.shell.runs_here() {
            return Err(InstallError::Unsupported);
        }
        // What the script itself needs (it downloads a manifest and unpacks an archive); better said now than half-way.
        // The PowerShell script uses the system's own `tar.exe` and says so itself when it is missing.
        let tools: &[&'static str] = match self.shell {
            ScriptShell::Sh => &["curl", "tar"],
            ScriptShell::PowerShell => &["curl"],
        };
        for &tool in tools {
            if find_here(tool).is_none() {
                return Err(InstallError::MissingTool(tool));
            }
        }
        let folder = Scratch::new();
        let script = folder.path().join(self.shell.file_name());
        let max_time = DOWNLOAD_SECONDS.to_string();
        let download = dogr_platform::spawn::curl()
            .args(["-fsSL", "--max-time", &max_time, "-o"])
            .arg(&script)
            .arg(&self.script_url)
            .stdin(Stdio::null())
            .output();
        match download {
            Ok(out) if out.status.success() && script.is_file() => {}
            Ok(out) => {
                let said = String::from_utf8_lossy(&out.stderr);
                return Err(InstallError::Download(tail(&said)));
            }
            Err(e) => return Err(InstallError::Download(e.to_string())),
        }
        // What the script printed is kept for the person only when something is wrong (see `run_script`).
        let ran = self.run_script(&script);
        // What counts is a core that runs, not the script's exit status: the official script ends with `ln -s herdr-core
        // hc`, which fails (and, under `set -e`, makes the script exit 1) when an old, dangling `hc` link is still in the
        // folder, although `herdr-core` was installed by then. The page was shown because no core ran before, so one
        // that runs now is the script's work.
        if let Some(found) = self.installed() {
            return Ok(found);
        }
        ran?;
        Err(InstallError::NotFound)
    }

    /// The program the installer left in its folder, if it runs.
    ///
    /// `herdr-core` is the program; `hc` is a link the installer adds when the name is free (likewise `dogr-backend` and
    /// `dgrn`). Either may be the one that is there, and the one taken must really run (a half-unpacked file would fail
    /// the first connection otherwise).
    ///
    /// # Returns
    /// The path of the first of [`Installer::programs`] that is a file (a dangling link is not) and passes the check.
    // TEST:install::tests[a_dangling_old_link_does_not_hide_a_successful_install]
    fn installed(&self) -> Option<PathBuf> {
        self.programs
            .iter()
            .map(|name| self.bin_dir.join(name))
            .find(|found| found.is_file() && (self.verify)(found))
    }

    /// Runs the downloaded script (with `sh`, or with PowerShell for a Windows script), ends it when it takes longer
    /// than the limit.
    ///
    /// # Parameters
    /// - `script`: the file.
    ///
    /// # Returns
    /// What it printed (both streams), or [`InstallError::Script`] with the last lines of it.
    fn run_script(&self, script: &Path) -> Result<String, InstallError> {
        let mut command = match self.shell {
            ScriptShell::Sh => dogr_platform::spawn::command("sh"),
            // `-ExecutionPolicy Bypass` is for this one run only: a downloaded script would otherwise be refused on a
            // computer whose policy forbids scripts. `-NonInteractive` makes a question end the script instead of
            // waiting for a person who cannot see the window.
            ScriptShell::PowerShell => {
                let mut command = dogr_platform::spawn::command("powershell");
                command.args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-File",
                ]);
                command
            }
        };
        command
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .arg(script);
        run_within(&mut command, self.run_limit)
    }
}

/// Runs an installer without input and ends it when it takes longer than a limit.
///
/// # Parameters
/// - `command`: the program with its arguments; its three streams are set here.
/// - `limit`: how long it may run.
///
/// # Returns
/// What it printed (both streams), or [`InstallError::Script`] with the last lines of it.
// TEST:install::tests[a_script_that_fails_says_what_it_printed]
pub fn run_within(command: &mut Command, limit: Duration) -> Result<String, InstallError> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| InstallError::Script(e.to_string()))?;
    // Both streams are read while the script runs, so a script that prints a lot cannot stop on a full pipe. The
    // readers are never waited for: a program the script left running (the core it restarts) may keep a pipe open
    // long after the script is done, and the window must not wait for that. What they have collected when the
    // script ends is what is shown.
    let printed = std::sync::Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
    let streams = [
        child
            .stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
        child
            .stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
    ];
    for mut stream in streams.into_iter().flatten() {
        let sink = printed.clone();
        std::thread::spawn(move || {
            let mut chunk = [0u8; 4096];
            while let Ok(n) = stream.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                if let Ok(mut all) = sink.lock() {
                    // A script that prints without end cannot fill the memory: the first megabyte is plenty.
                    if all.len() < 1_000_000 {
                        all.extend_from_slice(&chunk[..n]);
                    }
                }
            }
        });
    }
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() > limit => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(InstallError::Script(e.to_string())),
        }
    };
    // A moment for the readers to take the last bytes the script wrote.
    std::thread::sleep(Duration::from_millis(150));
    let printed = printed
        .lock()
        .map(|all| String::from_utf8_lossy(&all).into_owned())
        .unwrap_or_default();
    match status {
        Some(status) if status.success() => Ok(printed),
        Some(_) => Err(InstallError::Script(tail(&printed))),
        None => Err(InstallError::Script(format!(
            "took longer than the limit ({} s)\n{}",
            limit.as_secs(),
            tail(&printed)
        ))),
    }
}

/// A folder under the temp folder that is removed when this goes out of scope.
struct Scratch(PathBuf);

impl Scratch {
    /// Makes the folder (named by the process and a running count).
    fn new() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNT: AtomicU64 = AtomicU64::new(0);
        let folder = std::env::temp_dir().join(format!(
            "dogr-hc-install-{}-{}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::create_dir_all(&folder);
        Scratch(folder)
    }

    /// The folder.
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DGRN_POWERSHELL_LINE, DGRN_PS_SCRIPT_URL, DGRN_SCRIPT_URL, DGRN_SHELL_LINE, InstallError,
        Installer, POWERSHELL_LINE, SHELL_LINE, ScriptShell, command_line, dgrn_install_dir,
        dgrn_script_url, find_program, install_dir, tail,
    };
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    /// The line to copy is the official one of the system the app runs on.
    // TEST:install[command_line]
    #[test]
    fn the_line_to_copy_fits_the_system() {
        assert_eq!(
            command_line(),
            if cfg!(windows) {
                POWERSHELL_LINE
            } else {
                SHELL_LINE
            }
        );
        assert!(SHELL_LINE.contains("releases.herdr.dev/core/install.sh"));
        assert!(POWERSHELL_LINE.contains("releases.herdr.dev/core/install.ps1"));
    }

    /// A program is found in the folders of `PATH`, and in the usual program folders that the app adds to a short
    /// `PATH` (a Finder-started app has none of them), in that order.
    // TEST:install[find_program]
    #[cfg(unix)]
    #[test]
    fn a_program_is_found_in_the_path_or_the_usual_folders() {
        let home = Path::new("/home/me");
        let dirs = [
            PathBuf::from("/usr/bin"),
            PathBuf::from("/home/me/.local/bin"),
        ];
        let is_dir = |p: &Path| dirs.iter().any(|d| d == p);
        let files = [
            PathBuf::from("/usr/bin/curl"),
            PathBuf::from("/home/me/.local/bin/hc"),
        ];
        let is_file = |p: &Path| files.iter().any(|f| f == p);
        let short = OsString::from("/usr/bin:/bin");
        assert_eq!(
            find_program("curl", Some(&short), Some(home), &is_dir, &is_file),
            Some(PathBuf::from("/usr/bin/curl"))
        );
        // Not on the short path, but in a folder the app adds because it exists.
        assert_eq!(
            find_program("hc", Some(&short), Some(home), &is_dir, &is_file),
            Some(PathBuf::from("/home/me/.local/bin/hc"))
        );
        assert_eq!(
            find_program("nothing", Some(&short), Some(home), &is_dir, &is_file),
            None
        );
        // Without a home folder the folders of the path still count.
        assert_eq!(
            find_program("curl", Some(&short), None, &is_dir, &is_file),
            Some(PathBuf::from("/usr/bin/curl"))
        );
        assert_eq!(find_program("curl", None, None, &is_dir, &is_file), None);
    }

    /// The script's folder is its own default unless the environment names one.
    // TEST:install[install_dir]
    #[test]
    fn the_script_installs_where_its_own_default_or_the_environment_says() {
        let home = Path::new("/home/me");
        assert_eq!(
            install_dir(home, None),
            PathBuf::from("/home/me/.local/bin")
        );
        assert_eq!(
            install_dir(home, Some(OsString::new())),
            PathBuf::from("/home/me/.local/bin")
        );
        assert_eq!(
            install_dir(home, Some(OsString::from("/opt/hc"))),
            PathBuf::from("/opt/hc")
        );
    }

    /// The dogr-backend script is the README's, unless a release service is named; then the script comes from there.
    // TEST:install[dgrn_script_url]
    #[test]
    fn the_dogr_backend_script_comes_from_the_release_service_that_is_named() {
        let sh = ScriptShell::Sh;
        assert_eq!(dgrn_script_url(None, sh), DGRN_SCRIPT_URL);
        assert_eq!(dgrn_script_url(Some(OsString::new()), sh), DGRN_SCRIPT_URL);
        assert_eq!(
            dgrn_script_url(Some(OsString::from("  ")), sh),
            DGRN_SCRIPT_URL
        );
        assert_eq!(
            dgrn_script_url(Some(OsString::from("http://127.0.0.1:9/rel/")), sh),
            "http://127.0.0.1:9/rel/latest/download/install.sh"
        );
        // The line to copy and the address the button downloads are the same.
        assert_eq!(
            DGRN_SHELL_LINE,
            format!("curl -fsSL {DGRN_SCRIPT_URL} | sh")
        );
        let mut named = Installer::official_dgrn_with(Path::new("/home/me"), sh);
        named.script_url = dgrn_script_url(Some(OsString::from("http://127.0.0.1:9/rel")), sh);
        assert_eq!(
            named.shell_line(),
            "curl -fsSL http://127.0.0.1:9/rel/latest/download/install.sh | sh"
        );
        // The Windows script is the other file of the same release, and its line is the PowerShell one.
        let ps = ScriptShell::PowerShell;
        assert_eq!(dgrn_script_url(None, ps), DGRN_PS_SCRIPT_URL);
        assert_eq!(
            dgrn_script_url(Some(OsString::from("http://127.0.0.1:9/rel/")), ps),
            "http://127.0.0.1:9/rel/latest/download/install.ps1"
        );
        assert_eq!(
            DGRN_POWERSHELL_LINE,
            format!("powershell -c \"irm {DGRN_PS_SCRIPT_URL} | iex\"")
        );
        let mut windows = Installer::official_dgrn_with(Path::new("/home/me"), ps);
        windows.script_url = DGRN_PS_SCRIPT_URL.to_owned();
        assert_eq!(windows.shell_line(), DGRN_POWERSHELL_LINE);
    }

    /// The Windows script leaves its program in `%LOCALAPPDATA%\Programs\dogr-backend`, unless the environment names
    /// a folder; the shell script keeps its own default.
    // TEST:install[dgrn_install_dir]
    #[test]
    fn the_windows_script_installs_into_local_app_data_unless_the_environment_says() {
        let home = Path::new("/home/me");
        let ps = ScriptShell::PowerShell;
        let local = Some(OsString::from("/win/local"));
        let want = PathBuf::from("/win/local")
            .join("Programs")
            .join("dogr-backend");
        assert_eq!(dgrn_install_dir(home, None, local.clone(), ps), want);
        assert_eq!(
            dgrn_install_dir(home, Some(OsString::new()), local.clone(), ps),
            want
        );
        // A named folder wins over everything, as the script's own `DGRN_INSTALL_DIR` does.
        assert_eq!(
            dgrn_install_dir(home, Some(OsString::from("/opt/dgrn")), local, ps),
            PathBuf::from("/opt/dgrn")
        );
        // Without `LOCALAPPDATA` the usual place under the home folder stands in.
        assert_eq!(
            dgrn_install_dir(home, None, None, ps),
            home.join("AppData")
                .join("Local")
                .join("Programs")
                .join("dogr-backend")
        );
        // The shell script does not look at `LOCALAPPDATA` at all.
        assert_eq!(
            dgrn_install_dir(
                home,
                None,
                Some(OsString::from("/win/local")),
                ScriptShell::Sh
            ),
            PathBuf::from("/home/me/.local/bin")
        );
    }

    /// A PowerShell script is never run by `sh` (nor the other way round), so on a Unix system it ends at once with
    /// the plain "no installer here", before anything is downloaded.
    // TEST:install[can_install_dgrn_here, ScriptShell::runs_here]
    #[test]
    fn a_powershell_installer_runs_only_on_windows() {
        let mut installer =
            Installer::official_dgrn_with(Path::new("/home/me"), ScriptShell::PowerShell);
        // An address that could not be reached: a download would not end in `Unsupported`.
        installer.script_url = "http://127.0.0.1:9/install.ps1".to_owned();
        if cfg!(windows) {
            assert_ne!(installer.run(), Err(InstallError::Unsupported));
        } else {
            assert_eq!(installer.run(), Err(InstallError::Unsupported));
        }
        assert!(super::can_install_dgrn_here());
        assert_eq!(
            ScriptShell::here(),
            if cfg!(windows) {
                ScriptShell::PowerShell
            } else {
                ScriptShell::Sh
            }
        );
    }

    /// The dogr-backend installation looks for `dogr-backend` and `dgrn`, never for herdr-core's names.
    // TEST:install[Installer::official_dgrn]
    #[test]
    fn the_dogr_backend_installer_looks_for_its_own_program() {
        let installer = Installer::official_dgrn_with(Path::new("/home/me"), ScriptShell::Sh);
        assert_eq!(installer.programs, ["dogr-backend", "dgrn"]);
        // On Windows the programs carry their suffix, because the check looks for the files by their names.
        let windows = Installer::official_dgrn_with(Path::new("/home/me"), ScriptShell::PowerShell);
        assert_eq!(windows.programs, ["dogr-backend.exe", "dgrn.exe"]);
        assert_eq!(windows.shell, ScriptShell::PowerShell);
        assert_eq!(
            Installer::official(Path::new("/home/me")).programs,
            ["hc", "herdr-core"]
        );
    }

    /// The last lines are kept, empty ones dropped, and a very long one is cut.
    // TEST:install[tail]
    #[test]
    fn the_tail_keeps_the_last_lines_and_cuts_long_ones() {
        let many: String = (1..=20).map(|n| format!("line {n}\n\n")).collect();
        let kept = tail(&many);
        assert_eq!(kept.lines().count(), 8);
        assert!(kept.starts_with("line 13") && kept.ends_with("line 20"));
        let long = "x".repeat(1000);
        let cut = tail(&long);
        assert!(cut.chars().count() <= 301 && cut.ends_with('…'));
        assert_eq!(tail("  \n\n"), "");
    }

    /// A scratch installation: a fake script served as a `file://` address that writes a program into a folder of its
    /// own, so nothing touches the person's real `~/.local/bin` and nothing is downloaded.
    ///
    /// # Parameters
    /// - `name`: a name for the test's folder.
    /// - `script`: the text of the fake installer.
    ///
    /// # Returns
    /// The installer and the folder to remove afterwards.
    #[cfg(unix)]
    fn fake(name: &str, script: &str) -> (Installer, PathBuf) {
        let root =
            std::env::temp_dir().join(format!("dogr-install-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("served.sh");
        std::fs::write(&file, script).unwrap();
        let bin = root.join("bin");
        let installer = Installer {
            script_url: format!("file://{}", file.display()),
            env: vec![("HC_INSTALL_DIR".into(), bin.clone().into_os_string())],
            bin_dir: bin,
            programs: &["hc", "herdr-core"],
            run_limit: Duration::from_secs(20),
            shell: ScriptShell::Sh,
            // The fake installers write a file that is not a real core.
            verify: |_| true,
        };
        (installer, root)
    }

    /// A script that puts `hc` into the folder it is given is run, and the result is found.
    // TEST:install[Installer::run]
    #[cfg(unix)]
    #[test]
    fn a_script_that_installs_is_run_and_checked() {
        let (installer, root) = fake(
            "ok",
            "mkdir -p \"$HC_INSTALL_DIR\"\nprintf '#!/bin/sh\\n' > \"$HC_INSTALL_DIR/hc\"\necho installed\n",
        );
        let found = installer.run().expect("the fake installer works");
        assert_eq!(found, installer.bin_dir.join("hc"));
        let _ = std::fs::remove_dir_all(root);
    }

    /// The official script ends with a link step that fails when an old, dangling `hc` link is in the folder; it exits 1
    /// after the program was installed, and the install still counts (a core that runs is what was asked for).
    // TEST:install[Installer::installed]
    #[cfg(unix)]
    #[test]
    fn a_dangling_old_link_does_not_hide_a_successful_install() {
        let (installer, root) = fake(
            "dangling",
            "set -eu\nmkdir -p \"$HC_INSTALL_DIR\"\nln -s /nonexistent/gone \"$HC_INSTALL_DIR/hc\"\nprintf '#!/bin/sh\\n' > \"$HC_INSTALL_DIR/herdr-core\"\nln -s herdr-core \"$HC_INSTALL_DIR/hc\"\n",
        );
        let found = installer.run().expect("the program was installed");
        assert_eq!(found, installer.bin_dir.join("herdr-core"));
        let _ = std::fs::remove_dir_all(root);
    }

    /// The dogr-backend installer finds the program under either of its names, and takes no herdr-core for it.
    // TEST:install[Installer::installed]
    #[cfg(unix)]
    #[test]
    fn the_dogr_backend_installer_takes_its_own_names_only() {
        // The real installer leaves `dogr-backend` and, when the name is free, a link `dgrn`; either one counts.
        let (mut installer, root) = fake(
            "dgrn-name",
            "mkdir -p \"$HC_INSTALL_DIR\"\nprintf '#!/bin/sh\\n' > \"$HC_INSTALL_DIR/dgrn\"\n",
        );
        installer.programs = &["dogr-backend", "dgrn"];
        assert_eq!(installer.run(), Ok(installer.bin_dir.join("dgrn")));
        let _ = std::fs::remove_dir_all(root);
        // A script that leaves only herdr-core's names has not installed what was asked for.
        let (mut installer, root) = fake(
            "dgrn-other",
            "mkdir -p \"$HC_INSTALL_DIR\"\nprintf '#!/bin/sh\\n' > \"$HC_INSTALL_DIR/hc\"\n",
        );
        installer.programs = &["dogr-backend", "dgrn"];
        assert_eq!(installer.run(), Err(InstallError::NotFound));
        let _ = std::fs::remove_dir_all(root);
    }

    /// A script that fails reports what it printed, the last lines of both streams.
    // TEST:install[Installer::run]
    #[cfg(unix)]
    #[test]
    fn a_script_that_fails_says_what_it_printed() {
        let (installer, root) = fake(
            "fail",
            "echo 'looking' \necho 'hc: no build for this machine' >&2\nexit 3\n",
        );
        match installer.run() {
            Err(InstallError::Script(said)) => {
                assert!(said.contains("no build for this machine"), "{said}");
            }
            other => panic!("{other:?}"),
        }
        let _ = std::fs::remove_dir_all(root);
    }

    /// An address that cannot be read is a download problem, not a script problem.
    // TEST:install[Installer::run]
    #[cfg(unix)]
    #[test]
    fn a_download_that_fails_is_told_apart() {
        let (mut installer, root) = fake("nodownload", "exit 0\n");
        installer.script_url = format!("file://{}/missing.sh", root.display());
        assert!(matches!(installer.run(), Err(InstallError::Download(_))));
        let _ = std::fs::remove_dir_all(root);
    }

    /// A script that ends well but leaves no `hc` is its own case.
    // TEST:install[Installer::run]
    #[cfg(unix)]
    #[test]
    fn an_installer_that_leaves_no_hc_is_told_apart() {
        let (installer, root) = fake("empty", "echo nothing to do\n");
        assert_eq!(installer.run(), Err(InstallError::NotFound));
        let _ = std::fs::remove_dir_all(root);
    }

    /// A program that does not answer as herdr-core is not taken, even when the file is there.
    // TEST:install[Installer::run]
    #[cfg(unix)]
    #[test]
    fn a_file_that_does_not_run_as_the_core_is_not_taken() {
        let (mut installer, root) = fake(
            "broken",
            "mkdir -p \"$HC_INSTALL_DIR\"\nprintf 'x' > \"$HC_INSTALL_DIR/hc\"\n",
        );
        installer.verify = |_| false;
        assert_eq!(installer.run(), Err(InstallError::NotFound));
        let _ = std::fs::remove_dir_all(root);
    }

    /// A script that runs too long is ended, and the error says so.
    // TEST:install[Installer::run]
    #[cfg(unix)]
    #[test]
    fn a_script_that_never_ends_is_stopped() {
        let (mut installer, root) = fake("slow", "echo started\nsleep 30\n");
        installer.run_limit = Duration::from_millis(300);
        match installer.run() {
            Err(InstallError::Script(said)) => assert!(said.contains("took longer"), "{said}"),
            other => panic!("{other:?}"),
        }
        let _ = std::fs::remove_dir_all(root);
    }
}
