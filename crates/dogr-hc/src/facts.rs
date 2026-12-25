//! What a screen derives from a pane of the library's world: which agent runs in it, what it is doing, where it is.
//!
//! The library (`dogr_shell::Pane`) keeps what the core reported, as it was reported: the program's own name
//! (`program`), the state in one enum (`activity`), the foreground process. Which program counts as a coding agent,
//! and that only a program that names itself may have a state, is the app's policy, so it is kept here (the agent
//! table is the one of Collie, `bridge/mux/agents.ts`).
// TEST:facts::tests (this file)
use dogr_shell::{ActivityState, Pane};

/// The agent name of a pane that runs no agent.
pub const SHELL_AGENT: &str = "shell";

/// The agent names the apps know (the same list as `MUX_AGENT_NAMES` of Collie, `bridge/mux/agents.ts`, and `dgrm`, the
/// commander of dogr-pi-commander, which Collie does not know).
const AGENT_NAMES: [&str; 16] = [
    "agy",
    "antigravity",
    "claude",
    "codex",
    "cursor",
    "dgrm",
    "dsh-tui",
    "grok",
    "hermes",
    "kiro",
    "mcode",
    "muse",
    "omp",
    "openclaw",
    "opencode",
    "pi",
];

/// Names a program reports that differ from the agent name (`claude-code` is `claude`).
const AGENT_ALIASES: [(&str, &str); 2] = [("claude-code", "claude"), ("cursor-agent", "cursor")];

/// The agent name for a program name the core reported or saw running.
///
/// # Parameters
/// - `app`: the program's own name (`status.app`) or the foreground process name.
///
/// # Returns
/// The agent name, or `None` when the apps have no agent of that name.
// TEST:facts::tests[agent_names_follow_the_shared_table]
pub fn agent_for_app(app: &str) -> Option<&'static str> {
    let key = app.trim().to_lowercase();
    if key.is_empty() {
        return None;
    }
    let key = AGENT_ALIASES
        .iter()
        .find(|(from, _)| *from == key)
        .map_or(key.as_str(), |(_, to)| to);
    AGENT_NAMES.iter().copied().find(|name| *name == key)
}

/// What a program says it is doing, in the words the screens use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentStatus {
    /// Waiting for the next message.
    Idle,
    /// Working on a turn.
    Working,
    /// Stopped and needs a person (a question, a permission, an error).
    Blocked,
    /// Finished its turn.
    Done,
    /// No word from the program.
    Unknown,
}

impl AgentStatus {
    /// The status for the core's state word. `error` counts as blocked: the turn stopped and a person should look.
    ///
    /// # Parameters
    /// - `state`: `status.state` of a terminal record.
    pub fn from_state(state: &str) -> AgentStatus {
        match state {
            "idle" => AgentStatus::Idle,
            "working" => AgentStatus::Working,
            "blocked" | "error" => AgentStatus::Blocked,
            "done" => AgentStatus::Done,
            _ => AgentStatus::Unknown,
        }
    }

    /// The status for the library's state of a pane (the library already counts `error` as `Blocked`).
    ///
    /// # Parameters
    /// - `state`: `Pane::activity.state`.
    pub fn from_activity(state: ActivityState) -> AgentStatus {
        match state {
            ActivityState::Idle => AgentStatus::Idle,
            ActivityState::Working => AgentStatus::Working,
            ActivityState::Blocked => AgentStatus::Blocked,
            ActivityState::Done => AgentStatus::Done,
            // `ActivityState` is `non_exhaustive`: a state the library adds later shows as unknown until it has a dot.
            _ => AgentStatus::Unknown,
        }
    }
}

/// The last part of a folder path (`~` for home); empty for an empty path.
///
/// # Parameters
/// - `path`: a folder as the core reports it.
// TEST:facts::tests[folder_names_cut_the_path]
pub fn folder_name(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    trimmed.rsplit('/').next().unwrap_or_default().to_owned()
}

/// What a screen reads off one pane: the same facts the window's own pane type held before the library's world came.
#[derive(Clone, Debug, PartialEq)]
pub struct PaneFacts<'a> {
    /// The terminal's address (`t7` on this machine, `box/t7` on another).
    pub address: &'a str,
    /// The agent that runs in it (an entry of the agent names) or [`SHELL_AGENT`].
    pub agent: &'static str,
    /// What the program says it is doing; [`AgentStatus::Unknown`] unless a program names itself as a known agent.
    pub status: AgentStatus,
    /// The turn stopped on an error, not on a question.
    pub failed: bool,
    /// Where the program is now (the foreground process's folder, else the start folder), or empty.
    pub cwd: &'a str,
    /// The name the terminal was started with, or empty.
    pub name: &'a str,
    /// The title the program printed, or empty.
    pub title: &'a str,
    /// The foreground process name, or empty.
    pub command: &'a str,
    /// When the program last said what it does, else when the terminal started: milliseconds since the epoch, 0 when
    /// the core gave neither.
    pub since_ms: u64,
    /// How many turns the program has ended in this terminal, when the core counts them (`None` for Rex and older
    /// cores). A new `since_ms` with the same count is a change of the program's word, not a finished turn.
    pub turn: Option<u64>,
    /// The columns of the terminal's grid as the core has it now, or 0 when the core did not say.
    pub cols: u16,
    /// The rows of the terminal's grid as the core has it now, or 0 when the core did not say.
    pub rows: u16,
}

impl<'a> PaneFacts<'a> {
    /// Reads the facts off a pane.
    ///
    /// The rule is the one of the earlier window code: a program's own report wins; a program that names no app is
    /// told from the foreground process, without a state (only a report says what a program is doing); a program that
    /// names an app the apps have no agent for is a shell.
    ///
    /// # Parameters
    /// - `pane`: a pane of the library's world.
    ///
    /// # Returns
    /// The facts, borrowing the pane's own texts.
    // TEST:facts::tests[a_report_names_the_agent_and_its_state, a_program_without_a_report_is_named_by_its_process_without_a_status, an_app_with_no_agent_is_a_shell, a_state_without_a_program_is_not_trusted, the_facts_read_the_texts_and_the_grid]
    pub fn of(pane: &'a Pane) -> PaneFacts<'a> {
        let app = pane.program.as_deref().unwrap_or_default();
        let command = pane
            .foreground
            .as_ref()
            .and_then(|f| f.name.as_deref())
            .unwrap_or_default();
        let (agent, status, failed) = if !app.trim().is_empty() {
            match agent_for_app(app) {
                Some(agent) => (
                    agent,
                    AgentStatus::from_activity(pane.activity.state),
                    pane.activity.failed,
                ),
                None => (SHELL_AGENT, AgentStatus::Unknown, false),
            }
        } else if let Some(agent) = agent_for_app(command) {
            (agent, AgentStatus::Unknown, false)
        } else {
            (SHELL_AGENT, AgentStatus::Unknown, false)
        };
        PaneFacts {
            address: pane.id.0.native.as_str(),
            agent,
            status,
            failed,
            cwd: pane.cwd.as_deref().unwrap_or_default(),
            name: pane.name.as_deref().unwrap_or_default(),
            title: pane.title.as_deref().unwrap_or_default(),
            command,
            since_ms: pane.activity.since.unwrap_or(0),
            turn: pane.activity.turn,
            cols: pane.size.map_or(0, |s| s.cols),
            rows: pane.size.map_or(0, |s| s.rows),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dogr_shell::{
        Activity, Foreground, MachineId, ObjectId, PaneId, ScopedMachineId, Size, SizeOwner,
    };
    use std::collections::BTreeMap;

    /// A pane of the library's world with nothing reported.
    fn pane(address: &str) -> Pane {
        Pane {
            id: PaneId(ObjectId {
                machine: ScopedMachineId::new(
                    dogr_shell::ConnectionId::new("c"),
                    MachineId::new("m"),
                ),
                native: address.to_owned(),
            }),
            name: None,
            title: None,
            cwd: None,
            program: None,
            foreground: None,
            activity: Activity {
                state: ActivityState::Unknown,
                failed: false,
                since: None,
                turn: None,
            },
            size: None,
            size_owner: SizeOwner::Unknown,
            exited: None,
            labels: BTreeMap::new(),
        }
    }

    #[test]
    fn a_report_names_the_agent_and_its_state() {
        let mut t = pane("t1");
        t.program = Some("claude-code".into());
        t.activity.state = ActivityState::Blocked;
        let facts = PaneFacts::of(&t);
        assert_eq!(
            (facts.agent, facts.status, facts.failed),
            ("claude", AgentStatus::Blocked, false)
        );
        let mut e = pane("t2");
        e.program = Some("pi".into());
        e.activity.state = ActivityState::Blocked;
        e.activity.failed = true;
        let facts = PaneFacts::of(&e);
        assert_eq!(
            (facts.agent, facts.status, facts.failed),
            ("pi", AgentStatus::Blocked, true)
        );
    }

    #[test]
    fn a_program_without_a_report_is_named_by_its_process_without_a_status() {
        let mut t = pane("t1");
        t.foreground = Some(Foreground {
            name: Some("codex".into()),
            argv: Vec::new(),
            cwd: Some("/x".into()),
            pid: None,
        });
        t.cwd = Some("/x".into());
        let facts = PaneFacts::of(&t);
        assert_eq!((facts.agent, facts.status), ("codex", AgentStatus::Unknown));
        assert_eq!(facts.cwd, "/x");
        assert_eq!(facts.command, "codex");
        let mut shell = pane("t2");
        shell.foreground = Some(Foreground {
            name: Some("zsh".into()),
            argv: Vec::new(),
            cwd: None,
            pid: None,
        });
        assert_eq!(PaneFacts::of(&shell).agent, SHELL_AGENT);
    }

    #[test]
    fn an_app_with_no_agent_is_a_shell() {
        let mut t = pane("t1");
        t.program = Some("htop".into());
        t.activity.state = ActivityState::Working;
        let facts = PaneFacts::of(&t);
        assert_eq!(
            (facts.agent, facts.status),
            (SHELL_AGENT, AgentStatus::Unknown)
        );
    }

    /// The library keeps the state of any program; the window trusts it only from a program that names itself.
    #[test]
    fn a_state_without_a_program_is_not_trusted() {
        let mut t = pane("t1");
        t.activity.state = ActivityState::Working;
        t.activity.failed = true;
        let facts = PaneFacts::of(&t);
        assert_eq!(
            (facts.agent, facts.status, facts.failed),
            (SHELL_AGENT, AgentStatus::Unknown, false)
        );
        // A name of only blanks is no name.
        t.program = Some("  ".into());
        assert_eq!(PaneFacts::of(&t).status, AgentStatus::Unknown);
    }

    #[test]
    fn the_facts_read_the_texts_and_the_grid() {
        let mut t = pane("box/t4");
        t.name = Some("build".into());
        t.title = Some("make".into());
        t.activity.since = Some(5000);
        t.activity.turn = Some(2);
        t.size = Some(Size {
            cols: 132,
            rows: 43,
        });
        let facts = PaneFacts::of(&t);
        assert_eq!(facts.address, "box/t4");
        assert_eq!((facts.name, facts.title), ("build", "make"));
        assert_eq!((facts.since_ms, facts.turn), (5000, Some(2)));
        assert_eq!((facts.cols, facts.rows), (132, 43));
        // Nothing reported: empty texts, zero time, an unknown grid.
        let bare = pane("t1");
        let facts = PaneFacts::of(&bare);
        assert_eq!(
            (facts.cwd, facts.name, facts.title, facts.command),
            ("", "", "", "")
        );
        assert_eq!((facts.since_ms, facts.cols, facts.rows), (0, 0, 0));
        assert_eq!(facts.turn, None);
    }

    #[test]
    fn agent_names_follow_the_shared_table() {
        assert_eq!(agent_for_app("Claude-Code"), Some("claude"));
        assert_eq!(agent_for_app("cursor-agent"), Some("cursor"));
        assert_eq!(agent_for_app(" pi "), Some("pi"));
        assert_eq!(agent_for_app("dgrm"), Some("dgrm"));
        assert_eq!(agent_for_app(""), None);
        assert_eq!(agent_for_app("zsh"), None);
    }

    #[test]
    fn folder_names_cut_the_path() {
        assert_eq!(folder_name("/a/b/"), "b");
        assert_eq!(folder_name("~"), "~");
        assert_eq!(folder_name(""), "");
        assert_eq!(folder_name("/"), "");
    }
}
