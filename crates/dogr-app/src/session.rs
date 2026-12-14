//! Where the window gets its machines, spaces and panes from: one herdr-core connection and a watch of it.
//!
//! Two ways to reach a core:
//!
//! - **Scratch** (settings "Temporary session", or `DOGR_SESSION=scratch`): an [`IsolatedSession`], a core of its
//!   own (its own session name, `XDG_*` and `HOME` folders under /tmp) that is stopped and removed when the app
//!   ends. It never touches the owner's real terminals.
//! - **The person's own core** (the default; `DOGR_SESSION=default` or a session name): the core `hc` starts for
//!   the person, with the terminals and machines they already have in that session (`default` unless they named
//!   another one in the settings). Everything done in the window then happens for real.
//!
//! This module has no GPUI code, so the rules that do not need a window (labels of a new space, the shell to start) are
//! unit tested here.
// TEST:session::tests (this file)
use dogr_hc::compat::{Mismatch, check};
use dogr_hc::feed::{Feed, SPACE_LABEL, TAB_LABEL};
use dogr_hc::scratch::IsolatedSession;
use dogr_hc::update::{self, Reply};
use dogr_hc::{Launch, link};
use dogr_shell::herdr::{Connection, DocumentSnapshot, HerdrLive};
use dogr_shell::live::{StartOptions, StartSupport};
use dogr_shell::{ScopedMachineId, Size, World};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// The size a terminal starts with, in cells, when the core gives none (a terminal made new, or attached before the
/// core listed it); the view resizes it to the real size on its first paint.
pub const START_SIZE: (u16, u16) = (80, 24);

/// The grid a terminal is attached with and its screen state starts with.
///
/// Attaching tells the core a size, and the core gives the terminal that size at once (the newest viewer leads). So
/// the size the core already has is the one to ask for: the program is not shrunk to [`START_SIZE`] and grown again
/// when the view measures its pane (a visible reflow that is larger the larger the window is), and when the window
/// is as it was left, the first measure finds the same grid and changes nothing.
///
/// # Parameters
/// - `core`: the grid the core says the terminal has now (`DogrApp::core_grid`), if any.
///
/// # Returns
/// `core` when it is a usable grid (at least two columns and a row, the least the view works with), else
/// [`START_SIZE`].
// TEST:session::tests[a_terminal_starts_at_the_size_the_core_gives_it]
pub fn start_grid(core: Option<(u16, u16)>) -> (u16, u16) {
    core.filter(|&(cols, rows)| cols >= 2 && rows >= 1)
        .unwrap_or(START_SIZE)
}

/// A connection to a core, with what the window needs to follow it.
pub struct Backend {
    /// The connection; terminals, machines and layouts are asked through it.
    pub connection: Connection,
    /// The same connection as the library's handle (`crate::backend::Handle`): what the window asks about a pane of the core,
    /// the same way as about a pane of a Rex server.
    pub handle: Arc<HerdrLive>,
    /// The running follow-up of the core; dropping it stops the follow-up.
    pub feed: Feed,
    /// The first world, so the window can choose a pane before its first frame.
    pub first: World,
    /// The first documents (the layout of each machine), read in the same step as the first world.
    pub documents: DocumentSnapshot,
    /// Whether this is a scratch session (the person's own terminals are not involved).
    pub scratch: bool,
    /// The core's version, the version this app recommends, and what the start did about a core that was older.
    pub versions: CoreVersions,
}

/// What the start did about the version of the core.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Upgrade {
    /// The core was at least the recommended version: nothing to do.
    #[default]
    NotNeeded,
    /// The core was older and was updated (`hc update`) before the window opened; `from` is the version it had.
    Upgraded {
        /// The version the core ran before the update.
        from: String,
    },
    /// The core is older and could not be updated; the window works with it. The text is the reason.
    Failed {
        /// Why (the answer of `hc update`, or the version the core still runs).
        message: String,
    },
    /// The core is older but is not updated by the app: it is a scratch core made from the installed `hc`, and
    /// updating that program would change the person's own installation.
    Skipped,
}

/// The versions the settings page shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CoreVersions {
    /// The herdr-core version this app was made for ([`update::core_recommended`]).
    pub recommended: String,
    /// The version of the core the window is connected to now (empty when it did not say).
    pub current: String,
    /// What the start did when the core was older.
    pub upgrade: Upgrade,
}

/// What the "Update now" button of the settings is doing (the update the person asks for, as opposed to the one the start
/// makes by itself).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CoreUpdate {
    /// Nothing is running.
    #[default]
    Idle,
    /// `hc update` is running (the button waits).
    Busy,
    /// The last try did not work; the text is the core's own words.
    Failed(String),
}

/// Whether the settings offer to update the core now.
///
/// # Parameters
/// - `versions`: the version that runs, and the one the app recommends.
/// - `scratch`: whether the core is a scratch one: it runs from the installed `hc`, and updating that program would
///   change the person's own installation, so the app never does it.
///
/// # Returns
/// `true` when the core is older than the recommended version and is not a scratch one.
// TEST:session::tests[the_update_button_is_offered_for_an_older_core_of_the_persons_own]
pub fn can_update(versions: &CoreVersions, scratch: bool) -> bool {
    !scratch && update::is_older(&versions.current, &versions.recommended)
}

/// What to do about a core's version at start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Plan {
    /// The core is at least the recommended version.
    Fine,
    /// It is older, but a scratch core is never updated by the app.
    Skip,
    /// It is older: update it before the window opens.
    Update,
}

/// Decides what to do about a core's version.
///
/// # Parameters
/// - `have`: the version the connected core says it runs.
/// - `recommended`: the version the app recommends.
/// - `scratch`: whether the core is a scratch one (made from the installed `hc` for a test or a temporary session).
// TEST:session::tests[an_older_core_is_updated_unless_it_is_a_scratch_one]
fn plan(have: &str, recommended: &str, scratch: bool) -> Plan {
    match (update::is_older(have, recommended), scratch) {
        (false, _) => Plan::Fine,
        (true, true) => Plan::Skip,
        (true, false) => Plan::Update,
    }
}

/// The version a connected core says it runs.
fn version_of(connection: &Connection) -> String {
    connection.hello()["version"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

/// The words for a core that this app cannot work with, or `None` when the app can carry on.
///
/// A core that is too old is not refused here: `connect` updates it first, and when that fails the window still works
/// as well as it can and says so in the settings. A core of a newer generation, or one that lacks a method the app
/// calls, would fail in confusing ways, so the window shows the connection page instead.
///
/// # Parameters
/// - `mismatch`: what [`check`] found.
///
/// # Returns
/// The English sentence (data for the connection page, like the other connection errors), or `None` for a core that is
/// merely old.
// TEST:session::tests[a_core_that_does_not_fit_is_refused_but_an_old_one_is_updated_first]
fn refusal(mismatch: &Mismatch) -> Option<String> {
    match mismatch {
        Mismatch::TooOld { .. } => None,
        Mismatch::Newer { generation } => Some(format!(
            "this herdr-core speaks generation {generation} of the protocol, which this Dogr does not know yet: update Dogr"
        )),
        Mismatch::Missing(methods) => Some(format!(
            "this herdr-core lacks what Dogr calls ({}): update herdr-core with `hc update`",
            methods.join(", ")
        )),
    }
}

/// Connects again after the core was restarted by an update; the new core needs a moment to listen.
///
/// # Parameters
/// - `launch`: how to start `hc connect`.
fn reconnect(launch: &Launch) -> Result<Connection, String> {
    let mut last = String::new();
    for _ in 0..20 {
        match link::connect(launch) {
            Ok(connection) => return Ok(connection),
            Err(e) => last = e.to_string(),
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    Err(format!("connect: {last}"))
}

/// Starts the scratch core and follows it.
///
/// # Parameters
/// - `session`: the isolated session (the caller owns it and drops it when the app ends).
///
/// # Returns
/// The backend, or the text of what failed (for example `hc` is not installed).
pub fn start_scratch(session: &IsolatedSession) -> Result<Backend, String> {
    if !session.hc(&["server", "start"]) {
        return Err("the scratch core did not start (is `hc` on PATH?)".into());
    }
    connect(&session.launch(), true)
}

/// Connects to the person's own core in one session (`hc` starts it when it is not running).
///
/// # Parameters
/// - `name`: the session name, already cleaned (`default` is the core every `hc` command reaches without a name).
///
/// # Returns
/// The backend, or the text of what failed.
pub fn start_user(name: &str) -> Result<Backend, String> {
    connect(&Launch::session(name), false)
}

/// Connects and starts the watch.
///
/// # Parameters
/// - `launch`: how to start `hc connect`.
/// - `scratch`: whether the core is a scratch one.
fn connect(launch: &Launch, scratch: bool) -> Result<Backend, String> {
    // The library's error already says the way the install page expects when `hc` is missing (see `dogr_hc::link::connect`).
    let mut connection = link::connect(launch).map_err(|e| format!("connect: {}", e.message))?;
    let recommended = update::core_recommended();
    let mut versions = CoreVersions {
        recommended: recommended.to_owned(),
        current: version_of(&connection),
        upgrade: Upgrade::NotNeeded,
    };
    match plan(&versions.current, recommended, scratch) {
        Plan::Fine => {}
        Plan::Skip => versions.upgrade = Upgrade::Skipped,
        // An older core is updated before the window opens, so no connection has to be given up while the person is
        // working: `hc update` restarts the core (its terminals keep running) and the window connects to the new one.
        Plan::Update => match update::update_core(launch, recommended) {
            Ok(Reply::Updated(_) | Reply::Unchanged(_)) => {
                // Whatever `hc update` said, ask the core that runs now: an old core that kept running beside a newer
                // program is restarted by the update too.
                let from = versions.current.clone();
                drop(connection);
                connection = reconnect(launch)?;
                versions.current = version_of(&connection);
                versions.upgrade = if update::is_older(&versions.current, recommended) {
                    Upgrade::Failed {
                        message: format!("the core still runs {}", versions.current),
                    }
                } else {
                    Upgrade::Upgraded { from }
                };
            }
            Err(message) => versions.upgrade = Upgrade::Failed { message },
        },
    }
    // After the update step, so a core that was too old and has just been updated is judged by what it is now.
    if let Some(why) = check(&connection.info()).err().as_ref().and_then(refusal) {
        return Err(why);
    }
    // Epoch 1: the first feed of this window. A caller that follows a new connection after this one was lost uses a higher
    // number, so a late world of the old feed can be told and dropped.
    let (feed, first, documents) =
        Feed::start(&connection, 1).map_err(|e| format!("watch: {}", e.message))?;
    // The handle names the machine the core runs on, which only the first world tells.
    let handle = crate::backend::core_handle(&connection, &first)?;
    Ok(Backend {
        connection,
        handle,
        feed,
        first,
        documents,
        scratch,
        versions,
    })
}

/// The program that a new terminal starts.
///
/// # Parameters
/// - `scratch`: the core is a scratch one (it runs with an empty `HOME`, so the shell must not read start-up files).
/// - `remote`: the terminal is for another machine, which knows its own shell (zsh may not be there).
///
/// # Returns
/// The program and its arguments; empty means "the machine's own shell".
pub fn shell_argv(scratch: bool, remote: bool) -> Vec<String> {
    if remote || !scratch {
        Vec::new()
    } else {
        vec!["/bin/zsh".to_owned(), "-f".to_owned()]
    }
}

/// A new id for a space or a tab. Ids are local to a machine and only have to differ from each other: the time in
/// milliseconds plus a running count.
///
/// # Parameters
/// - `prefix`: `sp` for a space, `tb` for a tab.
pub fn fresh_id(prefix: &str) -> String {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let n = COUNT.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}-{millis:x}-{n}")
}

/// The labels of a terminal that opens a new space with one tab; herdr-app and Collie read the same labels, so such a
/// space looks the same everywhere.
pub fn new_space_labels() -> Vec<(String, String)> {
    labels_in(&fresh_id("sp"), &fresh_id("tb"))
}

/// The labels of a terminal in a given space and tab: a new tab of a space that exists, or the first tab of a space
/// whose id the caller made (it needs the id to remember things about the space, such as a worktree's base branch).
///
/// # Parameters
/// - `space`: the space id.
/// - `tab`: the tab id (made with [`fresh_id`] for a new tab).
// TEST:session::tests[labels_name_the_space_and_the_tab]
pub fn labels_in(space: &str, tab: &str) -> Vec<(String, String)> {
    vec![
        (SPACE_LABEL.to_owned(), space.to_owned()),
        (TAB_LABEL.to_owned(), tab.to_owned()),
    ]
}

/// The value of one label in a list of labels (the first with that key).
///
/// # Parameters
/// - `labels`: the labels.
/// - `key`: the label's name.
pub fn label_of<'a>(labels: &'a [(String, String)], key: &str) -> Option<&'a str> {
    labels
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

/// The environment every terminal of the app starts with: the same words herdr-app gives, so programs draw their
/// colours and pictures the same way in both.
// TEST:session::tests[a_new_terminal_is_started_kept_and_sized_like_before]
pub fn terminal_env() -> BTreeMap<String, String> {
    [
        ("TERM", "xterm-256color"),
        ("COLORTERM", "truecolor"),
        ("TERM_PROGRAM", "herdr"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .collect()
}

/// What to ask a backend for a new terminal: kept (a lost program is replaced by a shell, not by a closed pane), at the
/// start size, with the app's environment and the labels of the space and tab it belongs to.
///
/// What the app only wants as a default (the environment, the labels, `keep`) is left out where the backend does not
/// apply it, so the start still works there. What the caller asked for (a program, a folder) is always passed on: a
/// backend that cannot honor it refuses with its own reason, and the person is never told that a folder was used when it
/// was not.
///
/// # Parameters
/// - `support`: which fields the backend applies ([`dogr_shell::live::Live::start_support`]).
/// - `target`: the machine to start it on.
/// - `argv`: the program and its arguments; empty means the machine's own shell.
/// - `cwd`: the working directory there.
/// - `labels`: the labels to put on the terminal (the space and the tab it belongs to).
/// - `path`: the `PATH` for a terminal on this computer ([`crate::dgrs_tool::path_for_local_terminals`]), so that `dgrs` is
///   found there; `None` for every other machine (this computer's folders mean nothing there) and where the tool cannot be
///   offered. It is the whole value: the core replaces its own `PATH` with it, and keeps every other variable.
///
/// # Returns
/// The options for `Terminals::run`.
// TEST:session::tests[a_new_terminal_is_started_kept_and_sized_like_before, a_backend_that_applies_nothing_gets_only_what_was_asked, a_local_terminal_gets_the_path_with_the_dgrs_folder]
pub fn start_options(
    support: StartSupport,
    target: ScopedMachineId,
    argv: Vec<String>,
    cwd: Option<String>,
    labels: Vec<(String, String)>,
    path: Option<String>,
) -> StartOptions {
    // `StartOptions` may gain fields, so it is built with `new` and filled in.
    let mut options = StartOptions::new();
    options.machine = Some(target);
    options.argv = argv;
    options.cwd = cwd;
    // The size is only a hint: a backend whose terminal takes its size from the first viewer does not use it.
    options.size = Some(Size {
        cols: START_SIZE.0,
        rows: START_SIZE.1,
    });
    if support.env {
        options.env = terminal_env();
        // A backend that applies no environment (Rex) gets no `PATH` either: it is left to the machine's own.
        if let Some(path) = path {
            options.env.insert("PATH".to_owned(), path);
        }
    }
    if support.labels {
        options.labels = labels;
    }
    options.keep = support.keep;
    options
}

#[cfg(test)]
mod tests {
    use super::*;
    use dogr_shell::{ConnectionId, MachineId};

    #[test]
    fn the_update_button_is_offered_for_an_older_core_of_the_persons_own() {
        let versions = |current: &str| CoreVersions {
            recommended: "0.1.22".into(),
            current: current.into(),
            upgrade: Upgrade::NotNeeded,
        };
        assert!(can_update(&versions("0.1.13"), false));
        // A core that did not say its version counts as older.
        assert!(can_update(&versions(""), false));
        // Up to date, or newer: nothing to update.
        assert!(!can_update(&versions("0.1.22"), false));
        assert!(!can_update(&versions("0.2.0"), false));
        // A scratch core is never updated by the app.
        assert!(!can_update(&versions("0.1.13"), true));
    }

    #[test]
    fn a_core_that_does_not_fit_is_refused_but_an_old_one_is_updated_first() {
        // Old: `connect` updates it, so there is nothing to refuse here.
        let old = Mismatch::TooOld {
            have: "0.0.1".into(),
            need: "9.9.9".into(),
        };
        assert_eq!(refusal(&old), None);
        // Newer than the app knows, or missing a method it calls: refused, with the way out in the words.
        let newer = refusal(&Mismatch::Newer { generation: 2 }).expect("a newer core is refused");
        assert!(newer.contains("generation 2") && newer.contains("update Dogr"));
        let missing = refusal(&Mismatch::Missing(vec![
            "doc.get".into(),
            "terminal.keep".into(),
        ]))
        .expect("refused");
        assert!(missing.contains("doc.get, terminal.keep") && missing.contains("hc update"));
    }

    #[test]
    fn a_terminal_starts_at_the_size_the_core_gives_it() {
        // The core's grid is used as it is, large or small.
        assert_eq!(start_grid(Some((240, 63))), (240, 63));
        assert_eq!(start_grid(Some((2, 1))), (2, 1));
        // No size, or one the view cannot work with, starts at the default.
        assert_eq!(start_grid(None), START_SIZE);
        assert_eq!(start_grid(Some((1, 10))), START_SIZE);
        assert_eq!(start_grid(Some((80, 0))), START_SIZE);
    }

    #[test]
    fn labels_name_the_space_and_the_tab() {
        let labels = labels_in("sp-1", "tb-9");
        assert_eq!(label_of(&labels, SPACE_LABEL), Some("sp-1"));
        assert_eq!(label_of(&labels, TAB_LABEL), Some("tb-9"));
        assert_eq!(label_of(&labels, "other"), None);
    }

    #[test]
    fn a_new_space_gets_its_own_space_and_tab_ids() {
        let a = new_space_labels();
        let b = new_space_labels();
        assert_ne!(label_of(&a, SPACE_LABEL), label_of(&b, SPACE_LABEL));
        assert_ne!(label_of(&a, TAB_LABEL), label_of(&b, TAB_LABEL));
        assert!(label_of(&a, SPACE_LABEL).unwrap().starts_with("sp-"));
        assert!(label_of(&a, TAB_LABEL).unwrap().starts_with("tb-"));
    }

    #[test]
    fn a_new_terminal_is_started_kept_and_sized_like_before() {
        let target = ScopedMachineId::new(ConnectionId::new("core"), MachineId::new("studio"));
        let options = start_options(
            StartSupport::ALL,
            target.clone(),
            vec!["lazygit".to_owned()],
            Some("/work".to_owned()),
            labels_in("sp-1", "tb-1"),
            None,
        );
        assert_eq!(options.machine, Some(target));
        assert_eq!(options.argv, ["lazygit"]);
        assert_eq!(options.cwd.as_deref(), Some("/work"));
        assert!(options.keep);
        assert_eq!(options.size, Some(Size { cols: 80, rows: 24 }));
        assert_eq!(options.env["TERM"], "xterm-256color");
        assert_eq!(options.env["COLORTERM"], "truecolor");
        assert_eq!(options.env["TERM_PROGRAM"], "herdr");
        assert_eq!(options.env.len(), 3);
        assert_eq!(label_of(&options.labels, SPACE_LABEL), Some("sp-1"));
    }

    #[test]
    fn a_backend_that_applies_nothing_gets_only_what_was_asked() {
        let target = ScopedMachineId::new(ConnectionId::new("rex"), MachineId::new("box"));
        // The defaults (environment, labels, keep) are left out, so the start is not refused for them.
        let plain = start_options(
            StartSupport::NONE,
            target.clone(),
            Vec::new(),
            None,
            labels_in("sp-1", "tb-1"),
            None,
        );
        assert!(plain.env.is_empty() && plain.labels.is_empty() && !plain.keep);
        assert!(plain.argv.is_empty() && plain.cwd.is_none());
        // What the caller asked for stays, so the backend can explain a refusal.
        let asked = start_options(
            StartSupport::NONE,
            target,
            vec!["lazygit".to_owned()],
            Some("/work".to_owned()),
            Vec::new(),
            None,
        );
        assert_eq!(asked.argv, ["lazygit"]);
        assert_eq!(asked.cwd.as_deref(), Some("/work"));
    }

    #[test]
    fn a_local_terminal_gets_the_path_with_the_dgrs_folder() {
        let target = ScopedMachineId::new(ConnectionId::new("core"), MachineId::new("studio"));
        let path = Some("/c/bin:/usr/bin".to_owned());
        let with = |support, path: Option<String>| {
            start_options(support, target.clone(), Vec::new(), None, Vec::new(), path)
        };
        // The core applies it: the whole `PATH` is part of the environment, beside the three terminal words.
        let options = with(StartSupport::ALL, path.clone());
        assert_eq!(options.env["PATH"], "/c/bin:/usr/bin");
        assert_eq!(options.env.len(), 4);
        // No path asked for (another machine): the environment is what it was.
        assert!(!with(StartSupport::ALL, None).env.contains_key("PATH"));
        // A backend that applies no environment is not given one for the sake of `PATH`.
        assert!(with(StartSupport::NONE, path).env.is_empty());
    }

    #[test]
    fn an_older_core_is_updated_unless_it_is_a_scratch_one() {
        assert_eq!(plan("0.1.22", "0.1.22", false), Plan::Fine);
        assert_eq!(plan("0.2.0", "0.1.22", false), Plan::Fine);
        assert_eq!(plan("0.1.13", "0.1.22", false), Plan::Update);
        // A scratch core comes from the installed `hc`: updating it would change the person's own installation.
        assert_eq!(plan("0.1.13", "0.1.22", true), Plan::Skip);
        assert_eq!(plan("0.1.22", "0.1.22", true), Plan::Fine);
        // A core that does not say its version counts as older.
        assert_eq!(plan("", "0.1.22", false), Plan::Update);
    }

    #[test]
    fn only_a_local_scratch_shell_skips_the_start_up_files() {
        assert_eq!(shell_argv(true, false), ["/bin/zsh", "-f"]);
        assert!(shell_argv(true, true).is_empty());
        assert!(shell_argv(false, false).is_empty());
        assert!(shell_argv(false, true).is_empty());
    }
}
