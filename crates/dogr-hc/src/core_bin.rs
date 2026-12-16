//! Finding herdr-core (`hc`) on this computer, the way herdr-app does (`src/core_bin.rs` there).
//!
//! The app does not carry a core; it uses the one the person installed. Where it looks, in order: the program the person
//! chose in the setup page (`core` in `settings.json`), this process's `PATH` (completed with the usual folders at start,
//! see `dogr_platform::path`), the usual install folders, and last the `PATH` of the person's login shell (an app started
//! from the Dock or Finder is not started by a shell and does not have it; asking the shell takes a moment, so it is the
//! last resort). A candidate counts only when `--version` answers `hc ...`, because some window managers ship an unrelated
//! program called `hc`.
//!
//! What is found is remembered for the whole process ([`use_core`]) and every place that starts `hc` asks [`program`]
//! (`Launch`, the scratch session, `hc update`), so a core in a folder that is not on `PATH` (or one that is called
//! `herdr-core`, as the macOS bundle's program is) still works.
//!
//! `DOGR_CORE_DIRS` (folders separated like `PATH`) replaces every place to look: a check points it at an empty folder to
//! see the "herdr-core is missing" page on a computer that has one, or at a folder with a stand-in.
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// What a program that does not exist is called, for a run that must find no core (see [`start`]).
const NOWHERE: &str = "/nonexistent/herdr-core";

/// How long the person's login shell may take to say its `PATH` before the app goes on without it.
const LOGIN_SHELL_LIMIT: Duration = Duration::from_secs(3);

/// What the process knows about its core.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Known {
    /// Nothing was looked for (a test, or a program that only uses bare `hc`).
    Unknown,
    /// This program is the core.
    Found(PathBuf),
    /// A look was made with `DOGR_CORE_DIRS` and found nothing: the run must not fall back to a bare `hc`.
    Missing,
}

/// The core this process uses.
static KNOWN: Mutex<Known> = Mutex::new(Known::Unknown);

/// Reads [`KNOWN`] (a poisoned lock still holds a usable value).
fn known() -> Known {
    KNOWN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// Sets [`KNOWN`].
fn set_known(value: Known) {
    *KNOWN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = value;
}

/// The program to run for `hc`.
///
/// # Returns
/// The core [`use_core`] was given, or a bare `hc` (looked up on `PATH`) when none was; a program that cannot run when a
/// look with `DOGR_CORE_DIRS` found nothing.
pub fn program() -> PathBuf {
    program_for(&known())
}

/// The program a state of knowledge runs.
///
/// # Parameters
/// - `known`: what the process knows about its core.
// TEST:core_bin::tests[what_is_known_decides_the_program]
fn program_for(known: &Known) -> PathBuf {
    match known {
        Known::Found(bin) => bin.clone(),
        Known::Missing => PathBuf::from(NOWHERE),
        Known::Unknown => PathBuf::from("hc"),
    }
}

/// The core this process found, when it found one.
///
/// # Returns
/// The path, or `None` when none was found (or none was looked for).
pub fn found() -> Option<PathBuf> {
    match known() {
        Known::Found(bin) => Some(bin),
        _ => None,
    }
}

/// Uses this core from now on (`Launch`, the scratch session and `hc update` run it).
///
/// # Parameters
/// - `bin`: the program, checked by the caller (see [`version`]).
pub fn use_core(bin: PathBuf) {
    set_known(Known::Found(bin));
}

/// Looks for the core and remembers it; call it once at start, after `dogr_platform::path::complete_own`.
///
/// # Parameters
/// - `configured`: the program the person chose in the setup page, if any.
///
/// # Returns
/// The core, or `None` when there is none on this computer.
pub fn start(configured: Option<&str>) -> Option<PathBuf> {
    match find(configured) {
        Some(bin) => {
            use_core(bin.clone());
            Some(bin)
        }
        None => {
            // A run that was told where to look and found nothing must show the page, not quietly use a bare `hc`.
            if std::env::var_os("DOGR_CORE_DIRS").is_some() {
                set_known(Known::Missing);
            }
            None
        }
    }
}

/// What `--version` says when a program is herdr-core.
///
/// # Parameters
/// - `ok`: whether the program ended with success.
/// - `stdout`: what it printed.
///
/// # Returns
/// The line (`hc 0.1.22`), or `None` when this is some other program.
// TEST:core_bin::tests[only_an_answer_that_says_hc_counts]
pub fn parse_version(ok: bool, stdout: &str) -> Option<String> {
    let text = stdout.trim();
    (ok && text.starts_with("hc ")).then(|| text.to_owned())
}

/// Runs `bin --version`.
///
/// # Parameters
/// - `bin`: the program.
///
/// # Returns
/// `hc X.Y.Z` when `bin` is herdr-core and runs, else `None`.
pub fn version(bin: &Path) -> Option<String> {
    let out = dogr_platform::spawn::command(bin)
        .arg("--version")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    parse_version(out.status.success(), &String::from_utf8_lossy(&out.stdout))
}

/// Expands a leading `~/` in a path the person typed or chose.
///
/// # Parameters
/// - `path`: the text.
/// - `home`: the person's home folder.
// TEST:core_bin::tests[a_home_mark_is_expanded]
pub fn expand(path: &str, home: &Path) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => PathBuf::from(path),
    }
}

/// The two file names the core goes by (the program is `herdr-core`; `hc` is the name it is run by).
///
/// # Parameters
/// - `dir`: a folder.
fn names(dir: &Path) -> [PathBuf; 2] {
    let exe = std::env::consts::EXE_SUFFIX;
    [
        dir.join(format!("herdr-core{exe}")),
        dir.join(format!("hc{exe}")),
    ]
}

/// The usual places herdr-core gets installed: its own installer (`~/.local/bin`), Homebrew, mise, Nix, cargo, and on macOS
/// the signed bundle the installer keeps its program in.
///
/// # Parameters
/// - `home`: the person's home folder.
///
/// # Returns
/// The folders, most likely first. They need not exist.
// TEST:core_bin::tests[the_usual_folders_cover_the_installers]
pub fn usual_dirs(home: &Path) -> Vec<PathBuf> {
    if cfg!(windows) {
        let local = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData/Local"));
        return vec![local.join("Programs/herdr-core"), home.join(".cargo/bin")];
    }
    let mut dirs = vec![
        home.join(".local/bin"),
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
        home.join(".local/share/mise/shims"),
        home.join(".nix-profile/bin"),
        PathBuf::from("/run/current-system/sw/bin"),
        home.join(".cargo/bin"),
    ];
    if cfg!(target_os = "macos") {
        dirs.push(home.join(".local/share/herdr-core/current/Contents/MacOS"));
        // Older installers placed the bundle directly in `herdr-core`.
        dirs.push(home.join(".local/share/herdr-core/Herdr Core.app/Contents/MacOS"));
    } else if cfg!(target_os = "linux") {
        // Linuxbrew installs into /home/linuxbrew/.linuxbrew/bin rather than /opt/homebrew/bin.
        dirs.push(PathBuf::from("/home/linuxbrew/.linuxbrew/bin"));
    }
    dirs
}

/// The first candidate that is a file and that `runs`.
///
/// # Parameters
/// - `candidates`: programs to try, in order.
/// - `runs`: tells whether a file is herdr-core (a parameter so a test needs no real programs).
///
/// # Returns
/// The first match, or `None`.
// TEST:core_bin::tests[the_first_working_candidate_wins]
pub fn pick(candidates: Vec<PathBuf>, runs: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
    candidates.into_iter().find(|c| runs(c))
}

/// The person's home folder.
fn home() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .unwrap_or_default()
}

/// Looks for herdr-core.
///
/// # Parameters
/// - `configured`: the program the person chose in the setup page, if any (tried first).
///
/// # Returns
/// The first core found (see the module text for the order), or `None`.
pub fn find(configured: Option<&str>) -> Option<PathBuf> {
    let home = home();
    let runs = |p: &Path| p.is_file() && version(p).is_some();
    if let Some(chosen) = configured.map(str::trim).filter(|c| !c.is_empty())
        && let Some(found) = pick(vec![expand(chosen, &home)], &runs)
    {
        return Some(found);
    }
    // A check that replaces every place to look.
    if let Some(dirs) = std::env::var_os("DOGR_CORE_DIRS") {
        return pick(
            std::env::split_paths(&dirs)
                .flat_map(|d| names(&d))
                .collect(),
            &runs,
        );
    }
    // The quick places first; the login shell (slow) only when they have none.
    let path = std::env::var_os("PATH").unwrap_or_default();
    let quick: Vec<PathBuf> = std::env::split_paths(&path)
        .chain(usual_dirs(&home))
        .flat_map(|d| names(&d))
        .collect();
    pick(quick, &runs).or_else(|| {
        let login = login_shell_path()?;
        pick(
            std::env::split_paths(&login)
                .flat_map(|d| names(&d))
                .collect(),
            &runs,
        )
    })
}

/// The `PATH` the person's login shell sets up, or `None` when it does not answer quickly.
///
/// An app started from the Dock or Finder has only the system's short `PATH`; the person's own folders (Homebrew, mise,
/// Nix) are added by the shell's start-up files.
pub(crate) fn login_shell_path() -> Option<OsString> {
    if cfg!(windows) {
        return None;
    }
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
    let mut child = dogr_platform::spawn::command(shell)
        .args(["-lc", "printf 'dogr-path[%s]dogr-path' \"$PATH\""])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    // A slow or interactive start-up file must not hold up the app.
    let deadline = Instant::now() + LOGIN_SHELL_LIMIT;
    loop {
        if child.try_wait().ok()?.is_some() {
            break;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut out = String::new();
    std::io::Read::read_to_string(&mut child.stdout.take()?, &mut out).ok()?;
    login_path_answer(&out)
}

/// The `PATH` inside the probe's frame: a chatty start-up file prints around it, and a shell that does not speak sh
/// (nushell) answers an error, nothing, or `$PATH` as written.
///
/// # Parameters
/// - `out`: everything the shell printed.
///
/// # Returns
/// The path, or `None` when the frame is missing or empty.
// TEST:core_bin::tests[a_login_shell_answer_is_the_path_inside_the_frame]
pub fn login_path_answer(out: &str) -> Option<OsString> {
    let (_, rest) = out.split_once("dogr-path[")?;
    let (path, _) = rest.rsplit_once("]dogr-path")?;
    (!path.is_empty() && path != "$PATH").then(|| OsStr::new(path).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A core answers `hc X.Y.Z`; another `hc`, a failure and silence do not count.
    // TEST:core_bin[parse_version]
    #[test]
    fn only_an_answer_that_says_hc_counts() {
        assert_eq!(
            parse_version(true, "hc 0.1.22\n"),
            Some("hc 0.1.22".to_owned())
        );
        assert_eq!(parse_version(true, "herbstclient 0.9.5"), None);
        assert_eq!(parse_version(false, "hc 0.1.22"), None);
        assert_eq!(parse_version(true, ""), None);
    }

    /// A leading `~/` is the home folder; nothing else is changed.
    // TEST:core_bin[expand]
    #[test]
    fn a_home_mark_is_expanded() {
        let home = Path::new("/Users/me");
        assert_eq!(expand("~/bin/hc", home), PathBuf::from("/Users/me/bin/hc"));
        assert_eq!(expand("/opt/hc", home), PathBuf::from("/opt/hc"));
        assert_eq!(expand("rel/hc", home), PathBuf::from("rel/hc"));
    }

    /// The installer's own folder comes first, and the places of the other installers are there too.
    // TEST:core_bin[usual_dirs]
    #[cfg(unix)]
    #[test]
    fn the_usual_folders_cover_the_installers() {
        let home = Path::new("/Users/me");
        let dirs = usual_dirs(home);
        assert_eq!(dirs[0], home.join(".local/bin"));
        for expected in [
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/Users/me/.local/share/mise/shims",
            "/Users/me/.nix-profile/bin",
            "/run/current-system/sw/bin",
            "/Users/me/.cargo/bin",
        ] {
            assert!(dirs.contains(&PathBuf::from(expected)), "{expected}");
        }
        // The macOS bundle's program is called `herdr-core` and lives where no `PATH` has it.
        assert_eq!(
            dirs.contains(&home.join(".local/share/herdr-core/current/Contents/MacOS")),
            cfg!(target_os = "macos")
        );
        assert_eq!(
            dirs.contains(&PathBuf::from("/home/linuxbrew/.linuxbrew/bin")),
            cfg!(target_os = "linux")
        );
    }

    /// The first candidate that runs is taken; files that do not run are passed over.
    // TEST:core_bin[pick]
    #[test]
    fn the_first_working_candidate_wins() {
        let wanted = |p: &Path| p.ends_with("good");
        let list = vec![
            PathBuf::from("/a/bad"),
            PathBuf::from("/b/good"),
            PathBuf::from("/c/good"),
        ];
        assert_eq!(pick(list, &wanted), Some(PathBuf::from("/b/good")));
        assert_eq!(pick(vec![PathBuf::from("/a/bad")], &wanted), None);
        assert_eq!(pick(Vec::new(), &wanted), None);
    }

    /// The answer of a login shell is the text inside the frame, whatever the start-up files printed; garbage is refused.
    // TEST:core_bin[login_path_answer]
    #[test]
    fn a_login_shell_answer_is_the_path_inside_the_frame() {
        for path in [
            "/opt/homebrew/bin:/usr/bin::/bin",
            ".:/custom/bin:/usr/bin",
            "~/bin:/opt/$x/bin:bin",
        ] {
            let framed = format!("Welcome!\ndogr-path[{path}]dogr-path\nbye\n");
            assert_eq!(
                login_path_answer(&framed).as_deref(),
                Some(OsStr::new(path)),
                "{path:?}"
            );
        }
        for garbage in [
            "Error: nu::parser::missing_flag_param",
            "",
            "/usr/bin:/bin",
            "dogr-path[]dogr-path",
            "dogr-path[$PATH]dogr-path",
        ] {
            assert_eq!(login_path_answer(garbage), None, "{garbage:?}");
        }
    }

    /// With nothing known the program is a bare `hc`; a found core is the program; a look that found nothing in a place it
    /// was told about is a program that cannot run (so no bare `hc` is used by chance). The process wide state is not
    /// touched here, because other tests run beside this one.
    // TEST:core_bin[program_for]
    #[test]
    fn what_is_known_decides_the_program() {
        assert_eq!(program_for(&Known::Unknown), PathBuf::from("hc"));
        assert_eq!(
            program_for(&Known::Found(PathBuf::from("/x/herdr-core"))),
            PathBuf::from("/x/herdr-core")
        );
        assert_eq!(program_for(&Known::Missing), PathBuf::from(NOWHERE));
    }
}
