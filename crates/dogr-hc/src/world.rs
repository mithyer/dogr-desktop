//! What the core says about machines, spaces and panes, as plain data for a screen.
//!
//! Pure code, no connection: the terminals (`terminal.list` or the event stream), the machines (`machine.list`) and the
//! layout documents (`doc.get herdr-app`, one per machine) go in; a [`World`] comes out.
//!
//! The grouping is the one the iOS app already gets from Collie (`collie/bridge/mux/herdr-core/layout.ts`, `toSnapshot`),
//! so a space made in herdr-app, in Collie or here looks the same everywhere:
//!
//! ```text
//! label `herdr.space` -> space      label `herdr.tab` -> tab      core terminal (`t7`, `box/t7`) -> pane
//! ```
//!
//! The labels say where a terminal belongs; the document only gives names and the order. A terminal without the labels sits
//! in one implicit space. Only live terminals count, and a space or tab with no terminal is left out.
// TEST:world::tests (this file)
use serde_json::Value;
use std::collections::HashMap;

/// The label that names a terminal's space (herdr-app's own).
pub const SPACE_LABEL: &str = "herdr.space";
/// The label that names a terminal's tab.
pub const TAB_LABEL: &str = "herdr.tab";
/// The label with herdr-app's display name of a terminal's place, `"<space> / <tab>"`.
pub const WHERE_LABEL: &str = "where";
/// The label of a floating terminal (a quick command's window, see `docs/design.md`, "Floating terminals"): such a terminal is
/// not part of any space or tab, so no list shows it, until the person adds it to a tab (the label is then removed). Its value
/// is the number of the process of the app that made it, so that a terminal left behind by an app that is gone can be told.
pub const FLOAT_LABEL: &str = "dogr.float";
/// The name of the layout document herdr-app writes on every machine.
pub const LAYOUT_DOC: &str = "herdr-app";
/// The space that holds the terminals herdr-app does not show (no labels).
pub const IMPLICIT_SPACE_ID: &str = "herdr-core";
/// The one tab of the implicit space.
pub const IMPLICIT_TAB_ID: &str = "herdr-core.1";
/// The agent name of a pane that runs no agent.
pub const SHELL_AGENT: &str = "shell";

/// The agent names the apps know (the same list as `MUX_AGENT_NAMES` of Collie, `bridge/mux/agents.ts`).
const AGENT_NAMES: [&str; 15] = [
    "agy",
    "antigravity",
    "claude",
    "codex",
    "cursor",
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
}

/// One terminal, as a pane of a screen.
#[derive(Clone, Debug, PartialEq)]
pub struct Pane {
    /// Its address: `t7` on this machine, `box/t7` on another.
    pub address: String,
    /// The agent that runs in it (an entry of the agent names) or [`SHELL_AGENT`].
    pub agent: &'static str,
    /// What the program says it is doing.
    pub status: AgentStatus,
    /// The turn stopped on an error, not on a question.
    pub failed: bool,
    /// Where the program is now (the foreground process's folder, else the start folder). The core writes `~` for home.
    pub cwd: String,
    /// The name the terminal was started with, or empty.
    pub name: String,
    /// The title the program printed, or empty.
    pub title: String,
    /// The foreground process name, or empty.
    pub command: String,
    /// When the program last said what it does, else when the terminal started: milliseconds since the epoch, 0 when the
    /// core gave neither. The age text of a pane row counts from it.
    pub since_ms: u64,
    /// The columns of the terminal's grid as the core has it now (the window that was active last sets it), or 0 when
    /// the core did not say. The note "another window sets the size" compares it with this window's grid.
    pub cols: u16,
    /// The rows of the terminal's grid as the core has it now, or 0 when the core did not say.
    pub rows: u16,
}

/// One tab of a space: the panes that share a `herdr.tab` label.
#[derive(Clone, Debug, PartialEq)]
pub struct Tab {
    /// The tab id (the label value), local to its machine.
    pub id: String,
    /// The name somebody gave it, or its place number (`1`, `2`).
    pub label: String,
    /// Whether `label` is a name (not a number).
    pub named: bool,
    /// Its panes in the order the core lists them.
    pub panes: Vec<Pane>,
}

/// One space: the panes that share a `herdr.space` label.
#[derive(Clone, Debug, PartialEq)]
pub struct Space {
    /// The space id (the label value), local to its machine.
    pub id: String,
    /// The name to show: the document's name, else the place name in the `where` label, else the folder's name, else the id.
    pub label: String,
    /// Whether the layout document names the space (so the name is a person's choice).
    pub named: bool,
    /// The folder the space was made in, or empty.
    pub folder: String,
    /// Its tabs that hold a pane.
    pub tabs: Vec<Tab>,
}

impl Space {
    /// How many panes the space holds.
    pub fn pane_count(&self) -> usize {
        self.tabs.iter().map(|t| t.panes.len()).sum()
    }

    /// Every pane of the space, tab by tab.
    pub fn panes(&self) -> impl Iterator<Item = &Pane> {
        self.tabs.iter().flat_map(|t| t.panes.iter())
    }

    /// Whether this is the implicit space of terminals without labels.
    pub fn is_implicit(&self) -> bool {
        self.id == IMPLICIT_SPACE_ID
    }
}

/// How a machine's line is doing, as `machine.list` says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Connection {
    /// Reachable and answering.
    Connected,
    /// Dialling.
    Connecting,
    /// ssh needs a person (a password or a host-key question).
    NeedsLogin,
    /// Cannot be reached now.
    Unreachable,
    /// A state this build does not know (`needs_update` and later ones); the word is kept.
    Other(String),
}

impl Connection {
    /// The connection for the core's `state` word.
    pub fn from_state(state: &str) -> Connection {
        match state {
            "connected" => Connection::Connected,
            "connecting" => Connection::Connecting,
            "needs_login" => Connection::NeedsLogin,
            "unreachable" => Connection::Unreachable,
            other => Connection::Other(other.to_owned()),
        }
    }
}

/// An added machine, as `machine.list` shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct MachineInfo {
    /// The name here (`box` in `box/t7`).
    pub name: String,
    /// What the other core calls itself (its hostname).
    pub host: String,
    /// How it is reached: an ssh target or a command.
    pub target: String,
    /// Its hc version when last seen.
    pub version: String,
    /// The state of the line.
    pub connection: Connection,
    /// The core's own words for why it is not connected, or empty. Service text: show it as it is.
    pub why: String,
    /// A short-lived machine (a sandbox for a task): the screens leave it out.
    pub temporary: bool,
    /// `target` is a command, not an ssh target.
    pub via: bool,
}

impl MachineInfo {
    /// Reads one entry of `machine.list`.
    ///
    /// # Parameters
    /// - `entry`: the entry.
    ///
    /// # Returns
    /// The machine, or `None` when the entry has no name.
    pub fn from_entry(entry: &Value) -> Option<MachineInfo> {
        let text = |key: &str| entry[key].as_str().unwrap_or_default().to_owned();
        Some(MachineInfo {
            name: entry["name"].as_str().filter(|n| !n.is_empty())?.to_owned(),
            host: text("host"),
            target: text("target"),
            version: text("version"),
            connection: Connection::from_state(entry["state"].as_str().unwrap_or("connected")),
            why: text("why"),
            temporary: entry["temporary"].as_bool().unwrap_or(false),
            via: entry["via"].as_bool().unwrap_or(false),
        })
    }
}

/// One core's spaces: this machine's or an added machine's.
#[derive(Clone, Debug, PartialEq)]
pub struct MachineWorld {
    /// `None` for the machine the core runs on, else the name of the added machine.
    pub name: Option<String>,
    /// What the machine is called on a screen: the added machine's name, or the core's own host name for this one.
    pub display: String,
    /// The line to the machine; `None` for this machine (always connected).
    pub info: Option<MachineInfo>,
    /// Its spaces, in the document's order.
    pub spaces: Vec<Space>,
}

impl MachineWorld {
    /// Whether the machine answers (this machine always does).
    pub fn connected(&self) -> bool {
        self.info
            .as_ref()
            .is_none_or(|i| i.connection == Connection::Connected)
    }

    /// How many panes the machine holds.
    pub fn pane_count(&self) -> usize {
        self.spaces.iter().map(Space::pane_count).sum()
    }
}

/// Everything a screen shows: this machine first, then the added ones in the core's order.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct World {
    /// The machines.
    pub machines: Vec<MachineWorld>,
    /// The live floating terminals ([`FLOAT_LABEL`]) of every machine, kept out of the spaces so that no list shows them; the
    /// window finds a floating terminal here to know that it is still alive.
    pub floats: Vec<Floating>,
    /// The Dogr layout document and stable owning session for each machine key.
    pub layouts: HashMap<String, crate::layout::Source>,
}

/// A floating terminal: a pane that is in no space.
#[derive(Clone, Debug, PartialEq)]
pub struct Floating {
    /// The terminal, as a pane (its folder and program).
    pub pane: Pane,
    /// The value of the [`FLOAT_LABEL`] label: the process number of the app that made it.
    pub owner: String,
}

impl World {
    /// The pane with this address, if it is still there.
    ///
    /// # Parameters
    /// - `address`: `t7` or `box/t7`.
    pub fn pane(&self, address: &str) -> Option<&Pane> {
        self.machines
            .iter()
            .flat_map(|m| m.spaces.iter())
            .flat_map(Space::panes)
            .find(|p| p.address == address)
    }

    /// The floating terminal with this address, if it is still alive.
    ///
    /// # Parameters
    /// - `address`: `t7` or `box/t7`.
    // TEST:world::tests[a_floating_terminal_is_kept_out_of_the_spaces]
    pub fn float(&self, address: &str) -> Option<&Floating> {
        self.floats.iter().find(|f| f.pane.address == address)
    }
}

/// The last part of a folder path (`~` for home); empty for an empty path.
///
/// # Parameters
/// - `path`: a folder as the core reports it.
pub fn folder_name(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    trimmed.rsplit('/').next().unwrap_or_default().to_owned()
}

/// The two names in a `where` label (`"<space> / <tab>"`); the tab may be empty.
fn where_parts(terminal: &Value) -> (String, String) {
    let place = terminal["labels"][WHERE_LABEL].as_str().unwrap_or_default();
    match place.rsplit_once(" / ") {
        Some((space, tab)) => (space.trim().to_owned(), tab.trim().to_owned()),
        None => (place.trim().to_owned(), String::new()),
    }
}

/// Whether a terminal address belongs to `machine` (`None`: this machine, an address without a slash).
fn on_machine(address: &str, machine: Option<&str>) -> bool {
    match (address.split_once('/'), machine) {
        (None, None) => true,
        (Some((prefix, _)), Some(name)) => prefix == name,
        _ => false,
    }
}

/// A space or a tab while the terminals are being sorted into it.
struct Draft<'a> {
    id: String,
    name: String,
    folder: String,
    tabs: Vec<TabDraft<'a>>,
}

/// A tab while the terminals are being sorted into it.
struct TabDraft<'a> {
    id: String,
    name: String,
    terminals: Vec<&'a Value>,
}

/// One terminal as a pane.
fn to_pane(terminal: &Value) -> Pane {
    let status = &terminal["status"];
    let app = status["app"].as_str().unwrap_or_default();
    let command = terminal["foreground"]["name"].as_str().unwrap_or_default();
    // The program's own report wins; a program that names no app is told from the foreground process, without a status
    // (only a report says what a program is doing). A program that names an app the apps have no agent for is a shell.
    let (agent, status_word, failed) = if !app.trim().is_empty() {
        match agent_for_app(app) {
            Some(agent) => {
                let state = status["state"].as_str().unwrap_or_default();
                (agent, AgentStatus::from_state(state), state == "error")
            }
            None => (SHELL_AGENT, AgentStatus::Unknown, false),
        }
    } else if let Some(agent) = agent_for_app(command) {
        (agent, AgentStatus::Unknown, false)
    } else {
        (SHELL_AGENT, AgentStatus::Unknown, false)
    };
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    let cwd = match terminal["foreground"]["cwd"].as_str() {
        Some(cwd) if !cwd.is_empty() => cwd.to_owned(),
        _ => text(&terminal["cwd"]),
    };
    Pane {
        address: text(&terminal["address"]),
        agent,
        status: status_word,
        failed,
        cwd,
        name: text(&terminal["name"]),
        title: text(&terminal["title"]),
        command: command.to_owned(),
        // The core's own sort key (`hc ls` orders by it): the last status change, else the start.
        since_ms: terminal["status_ms"]
            .as_u64()
            .or_else(|| terminal["created_ms"].as_u64())
            .unwrap_or(0),
        // The core's current grid; a missing or absurd number counts as unknown.
        cols: terminal["cols"]
            .as_u64()
            .and_then(|n| u16::try_from(n).ok())
            .unwrap_or(0),
        rows: terminal["rows"]
            .as_u64()
            .and_then(|n| u16::try_from(n).ok())
            .unwrap_or(0),
    }
}

/// Whether a terminal record is a floating one (it has the [`FLOAT_LABEL`] label with a text).
fn is_float(terminal: &Value) -> bool {
    terminal["labels"][FLOAT_LABEL]
        .as_str()
        .is_some_and(|v| !v.is_empty())
}

/// The live floating terminals of every machine.
///
/// # Parameters
/// - `terminals`: the terminal records (`terminal.list` / the event stream).
///
/// # Returns
/// One entry per live terminal that has the [`FLOAT_LABEL`] label.
// TEST:world::tests[a_floating_terminal_is_kept_out_of_the_spaces]
pub fn build_floats(terminals: &[Value]) -> Vec<Floating> {
    terminals
        .iter()
        .filter(|t| t["state"] == "live" && is_float(t))
        .map(|t| Floating {
            pane: to_pane(t),
            owner: t["labels"][FLOAT_LABEL]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        })
        .collect()
}

/// Sorts one machine's terminals into spaces and tabs.
///
/// Only live terminals of that machine become panes. Spaces and tabs keep the document's order; ids the document does not
/// know follow in the order the terminals are listed. A space or tab with no pane is left out, so every count is a count of
/// what is shown. Terminals without the labels fill one implicit space, last.
///
/// # Parameters
/// - `terminals`: the terminal records (`terminal.list` / the event stream), of every machine; others are skipped.
/// - `layout`: the machine's `herdr-app` document (`value` of `doc.get`), or `None` when it was never written or cannot be read.
/// - `machine`: `None` for this machine, else its name.
///
/// # Returns
/// The spaces.
pub fn build_spaces(
    terminals: &[Value],
    layout: Option<&Value>,
    machine: Option<&str>,
) -> Vec<Space> {
    let live: Vec<&Value> = terminals
        .iter()
        .filter(|t| {
            t["state"] == "live"
                && !is_float(t)
                && on_machine(t["address"].as_str().unwrap_or_default(), machine)
        })
        .collect();
    let mut spaces: Vec<Draft> = Vec::new();
    let mut by_space: HashMap<String, usize> = HashMap::new();
    for space in layout
        .and_then(|l| l["spaces"].as_array())
        .into_iter()
        .flatten()
    {
        let id = space["id"].as_str().unwrap_or_default();
        if id.is_empty() || by_space.contains_key(id) {
            continue;
        }
        let tabs = space["tabs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| {
                let tab_id = t["id"].as_str().filter(|s| !s.is_empty())?;
                Some(TabDraft {
                    id: tab_id.to_owned(),
                    name: t["name"].as_str().unwrap_or_default().to_owned(),
                    terminals: Vec::new(),
                })
            })
            .collect();
        by_space.insert(id.to_owned(), spaces.len());
        spaces.push(Draft {
            id: id.to_owned(),
            name: space["name"].as_str().unwrap_or_default().to_owned(),
            folder: space["folder"].as_str().unwrap_or_default().to_owned(),
            tabs,
        });
    }
    let mut implicit: Option<Draft> = None;
    for terminal in live {
        let space_id = terminal["labels"][SPACE_LABEL].as_str().unwrap_or_default();
        let tab_id = terminal["labels"][TAB_LABEL].as_str().unwrap_or_default();
        if space_id.is_empty() || tab_id.is_empty() {
            implicit
                .get_or_insert_with(|| Draft {
                    id: IMPLICIT_SPACE_ID.to_owned(),
                    name: String::new(),
                    folder: String::new(),
                    tabs: vec![TabDraft {
                        id: IMPLICIT_TAB_ID.to_owned(),
                        name: String::new(),
                        terminals: Vec::new(),
                    }],
                })
                .tabs[0]
                .terminals
                .push(terminal);
            continue;
        }
        let at = *by_space.entry(space_id.to_owned()).or_insert_with(|| {
            spaces.push(Draft {
                id: space_id.to_owned(),
                name: String::new(),
                folder: String::new(),
                tabs: Vec::new(),
            });
            spaces.len() - 1
        });
        let space = &mut spaces[at];
        let tab_at = match space.tabs.iter().position(|t| t.id == tab_id) {
            Some(i) => i,
            None => {
                space.tabs.push(TabDraft {
                    id: tab_id.to_owned(),
                    name: String::new(),
                    terminals: Vec::new(),
                });
                space.tabs.len() - 1
            }
        };
        space.tabs[tab_at].terminals.push(terminal);
    }
    spaces.extend(implicit);
    spaces.into_iter().filter_map(finish_space).collect()
}

/// A finished space from its draft, or `None` when no tab holds a terminal.
fn finish_space(draft: Draft) -> Option<Space> {
    let shown: Vec<&TabDraft> = draft
        .tabs
        .iter()
        .filter(|t| !t.terminals.is_empty())
        .collect();
    let first = *shown.first()?.terminals.first()?;
    let label = if draft.id == IMPLICIT_SPACE_ID {
        IMPLICIT_SPACE_ID.to_owned()
    } else if !draft.name.is_empty() {
        draft.name.clone()
    } else if !where_parts(first).0.is_empty() {
        where_parts(first).0
    } else {
        let cwd = match first["foreground"]["cwd"].as_str() {
            Some(c) if !c.is_empty() => c,
            _ => first["cwd"]
                .as_str()
                .filter(|c| !c.is_empty())
                .unwrap_or(&draft.folder),
        };
        let name = folder_name(cwd);
        if name.is_empty() {
            draft.id.clone()
        } else {
            name
        }
    };
    let tabs = shown
        .iter()
        .enumerate()
        .map(|(index, tab)| {
            // A tab is shown by its place among the tabs that hold a pane, the way herdr-app numbers them.
            let place = (index + 1).to_string();
            let named = !tab.name.is_empty();
            let label = if named {
                tab.name.clone()
            } else {
                Some(where_parts(tab.terminals[0]).1)
                    .filter(|w| !w.is_empty())
                    .unwrap_or(place)
            };
            Tab {
                id: tab.id.clone(),
                label,
                named,
                panes: tab.terminals.iter().map(|t| to_pane(t)).collect(),
            }
        })
        .collect();
    Some(Space {
        id: draft.id.clone(),
        named: !draft.name.is_empty(),
        label,
        folder: draft.folder,
        tabs,
    })
}

/// Builds everything a screen shows.
///
/// # Parameters
/// - `hello`: what the core said at connect (`Core::hello`); its `core.name` names this machine.
/// - `machines`: the result of `machine.list`.
/// - `terminals`: the live terminals of this machine and the connected ones (`EventLines::live_for(..)["terminals"]`).
/// - `docs`: the layout document of each machine by name; this machine's under the empty name.
///
/// # Returns
/// This machine first, then each added machine in the core's order.
pub fn build_world(
    hello: &Value,
    machines: &Value,
    terminals: &[Value],
    docs: &HashMap<String, Value>,
) -> World {
    let local_name = hello["core"]["name"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let mut out = vec![MachineWorld {
        name: None,
        display: local_name,
        info: None,
        spaces: build_spaces(terminals, docs.get(""), None),
    }];
    for entry in machines["machines"].as_array().into_iter().flatten() {
        let Some(info) = MachineInfo::from_entry(entry) else {
            continue;
        };
        out.push(MachineWorld {
            name: Some(info.name.clone()),
            display: info.name.clone(),
            spaces: build_spaces(terminals, docs.get(&info.name), Some(&info.name)),
            info: Some(info),
        });
    }
    World {
        machines: out,
        floats: build_floats(terminals),
        layouts: HashMap::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A live terminal record with the labels of a space and a tab.
    fn term(address: &str, space: &str, tab: &str) -> Value {
        json!({"address": address, "state": "live", "cwd": "/work/app", "labels": {"herdr.space": space, "herdr.tab": tab}})
    }

    // TEST:world[a_floating_terminal_is_kept_out_of_the_spaces]
    #[test]
    fn a_floating_terminal_is_kept_out_of_the_spaces() {
        let mut floating = json!({"address": "t2", "state": "live", "labels": {"dogr.float": "1"}});
        let tabbed = term("t1", "sp1", "tb1");
        // A float with the label emptied (the person added it to a tab) is an ordinary terminal again.
        floating["labels"]["herdr.space"] = json!("sp1");
        let mut adopted = floating.clone();
        adopted["address"] = json!("t3");
        adopted["labels"]["dogr.float"] = json!("");
        let terminals = vec![tabbed, floating, adopted];
        let spaces = build_spaces(&terminals, None, None);
        let panes: Vec<&str> = spaces
            .iter()
            .flat_map(Space::panes)
            .map(|p| p.address.as_str())
            .collect();
        assert_eq!(panes, ["t1", "t3"]);
        let floats = build_floats(&terminals);
        assert_eq!(floats.len(), 1);
        assert_eq!(floats[0].pane.address, "t2");
        assert_eq!(floats[0].owner, "1");
        // A finished float is not a float any more.
        let done = json!({"address": "t4", "state": "done", "labels": {"dogr.float": "1"}});
        assert!(build_floats(&[done]).is_empty());
    }

    // TEST:world[since_is_the_last_status_change_else_the_start]
    #[test]
    fn since_is_the_last_status_change_else_the_start() {
        let mut said = term("t1", "sp1", "tb1");
        said["created_ms"] = json!(1000);
        said["status_ms"] = json!(5000);
        let mut silent = term("t2", "sp1", "tb1");
        silent["created_ms"] = json!(2000);
        let bare = term("t3", "sp1", "tb1");
        assert_eq!(to_pane(&said).since_ms, 5000);
        assert_eq!(to_pane(&silent).since_ms, 2000);
        assert_eq!(to_pane(&bare).since_ms, 0);
    }

    #[test]
    fn labels_make_spaces_and_tabs_in_the_order_of_the_document() {
        let layout = json!({"spaces": [
            {"id": "sp2", "name": "second", "folder": "/b", "tabs": [{"id": "tb3", "name": ""}]},
            {"id": "sp1", "name": "", "folder": "/a", "tabs": [{"id": "tb1", "name": "build"}, {"id": "tb2", "name": ""}]},
        ]});
        let terminals = vec![
            term("t1", "sp1", "tb2"),
            term("t2", "sp1", "tb1"),
            term("t3", "sp2", "tb3"),
        ];
        let spaces = build_spaces(&terminals, Some(&layout), None);
        assert_eq!(spaces.len(), 2);
        assert_eq!(
            (
                spaces[0].id.as_str(),
                spaces[0].label.as_str(),
                spaces[0].named
            ),
            ("sp2", "second", true)
        );
        // The first space has no name: its label is the folder of its first pane.
        assert_eq!((spaces[1].label.as_str(), spaces[1].named), ("app", false));
        let tabs: Vec<_> = spaces[1]
            .tabs
            .iter()
            .map(|t| (t.id.as_str(), t.label.as_str(), t.named))
            .collect();
        assert_eq!(tabs, vec![("tb1", "build", true), ("tb2", "2", false)]);
        assert_eq!(spaces[1].pane_count(), 2);
    }

    #[test]
    fn terminals_the_document_does_not_know_follow_in_listing_order() {
        let terminals = vec![
            term("t1", "spB", "tb1"),
            term("t2", "spA", "tb1"),
            term("t3", "spB", "tb2"),
        ];
        let spaces = build_spaces(&terminals, None, None);
        let ids: Vec<_> = spaces.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, vec!["spB", "spA"]);
        assert_eq!(spaces[0].tabs.len(), 2);
    }

    #[test]
    fn unlabelled_terminals_share_one_implicit_space_last() {
        let mut bare = term("t9", "", "");
        bare["labels"] = json!({});
        let spaces = build_spaces(&[bare, term("t1", "sp1", "tb1")], None, None);
        assert_eq!(spaces.last().unwrap().id, IMPLICIT_SPACE_ID);
        assert!(spaces.last().unwrap().is_implicit());
        assert_eq!(spaces.last().unwrap().label, IMPLICIT_SPACE_ID);
        assert_eq!(spaces.len(), 2);
    }

    #[test]
    fn finished_terminals_and_empty_spaces_are_left_out() {
        let mut done = term("t1", "sp1", "tb1");
        done["state"] = json!("finished");
        let layout = json!({"spaces": [{"id": "sp1", "name": "gone", "folder": "", "tabs": [{"id": "tb1", "name": ""}]}]});
        assert!(build_spaces(&[done], Some(&layout), None).is_empty());
    }

    #[test]
    fn a_machine_gets_only_its_own_terminals() {
        let terminals = vec![
            term("t1", "sp1", "tb1"),
            term("box/t1", "sp1", "tb1"),
            term("other/t2", "sp9", "tb9"),
        ];
        let local = build_spaces(&terminals, None, None);
        let box_spaces = build_spaces(&terminals, None, Some("box"));
        assert_eq!(local[0].tabs[0].panes[0].address, "t1");
        assert_eq!(box_spaces[0].tabs[0].panes[0].address, "box/t1");
        assert_eq!(box_spaces.len(), 1);
    }

    #[test]
    fn the_where_label_names_a_space_the_document_does_not() {
        let mut t = term("t1", "sp1", "tb1");
        t["labels"]["where"] = json!("herdogr / docs");
        let spaces = build_spaces(&[t], None, None);
        assert_eq!(spaces[0].label, "herdogr");
        assert_eq!(spaces[0].tabs[0].label, "docs");
        assert!(!spaces[0].tabs[0].named);
    }

    #[test]
    fn the_folder_of_the_running_program_names_a_space_last() {
        let mut t = term("t1", "sp1", "tb1");
        t["foreground"] = json!({"name": "zsh", "cwd": "/Users/me/projects/herdogr/"});
        assert_eq!(build_spaces(&[t], None, None)[0].label, "herdogr");
        let mut home = term("t2", "sp2", "tb1");
        home["cwd"] = json!("~");
        assert_eq!(build_spaces(&[home], None, None)[0].label, "~");
    }

    #[test]
    fn a_report_names_the_agent_and_its_state() {
        let mut t = term("t1", "sp1", "tb1");
        t["status"] = json!({"app": "claude-code", "state": "blocked", "kind": "permission"});
        let pane = &build_spaces(&[t], None, None)[0].tabs[0].panes[0];
        assert_eq!(
            (pane.agent, pane.status, pane.failed),
            ("claude", AgentStatus::Blocked, false)
        );
        let mut e = term("t2", "sp1", "tb1");
        e["status"] = json!({"app": "pi", "state": "error", "kind": ""});
        let pane = &build_spaces(&[e], None, None)[0].tabs[0].panes[0];
        assert_eq!(
            (pane.agent, pane.status, pane.failed),
            ("pi", AgentStatus::Blocked, true)
        );
    }

    #[test]
    fn a_program_without_a_report_is_named_by_its_process_without_a_status() {
        let mut t = term("t1", "sp1", "tb1");
        t["foreground"] = json!({"name": "codex", "cwd": "/x"});
        let pane = &build_spaces(&[t], None, None)[0].tabs[0].panes[0];
        assert_eq!((pane.agent, pane.status), ("codex", AgentStatus::Unknown));
        assert_eq!(pane.cwd, "/x");
        let mut shell = term("t2", "sp1", "tb1");
        shell["foreground"] = json!({"name": "zsh", "cwd": "/x"});
        assert_eq!(
            build_spaces(&[shell], None, None)[0].tabs[0].panes[0].agent,
            SHELL_AGENT
        );
    }

    #[test]
    fn an_app_with_no_agent_is_a_shell() {
        let mut t = term("t1", "sp1", "tb1");
        t["status"] = json!({"app": "htop", "state": "working", "kind": ""});
        let pane = &build_spaces(&[t], None, None)[0].tabs[0].panes[0];
        assert_eq!(
            (pane.agent, pane.status),
            (SHELL_AGENT, AgentStatus::Unknown)
        );
    }

    #[test]
    fn a_pane_keeps_the_grid_the_core_reports() {
        let mut t = term("t1", "sp1", "tb1");
        t["cols"] = json!(132);
        t["rows"] = json!(43);
        let pane = &build_spaces(&[t], None, None)[0].tabs[0].panes[0];
        assert_eq!((pane.cols, pane.rows), (132, 43));
    }

    #[test]
    fn a_missing_or_absurd_grid_counts_as_unknown() {
        // No size at all (an older core), and a number that does not fit a grid.
        let mut t = term("t1", "sp1", "tb1");
        let plain = build_spaces(&[t.clone()], None, None)[0].tabs[0].panes[0].clone();
        assert_eq!((plain.cols, plain.rows), (0, 0));
        t["cols"] = json!(70000);
        t["rows"] = json!(-3);
        let odd = &build_spaces(&[t], None, None)[0].tabs[0].panes[0];
        assert_eq!((odd.cols, odd.rows), (0, 0));
    }

    #[test]
    fn the_world_lists_this_machine_first_with_its_name_and_the_added_ones_after() {
        let hello = json!({"core": {"name": "studio", "id": "abc"}});
        let machines = json!({"machines": [
            {"name": "box", "host": "box.lan", "target": "me@box", "version": "0.1.22", "state": "needs_login", "why": "password", "temporary": false, "via": false},
            {"name": "", "state": "connected"},
        ]});
        let terminals = vec![term("t1", "sp1", "tb1"), term("box/t4", "sp7", "tb1")];
        let world = build_world(&hello, &machines, &terminals, &HashMap::new());
        assert_eq!(world.machines.len(), 2);
        assert_eq!(world.machines[0].display, "studio");
        assert!(world.machines[0].connected());
        let box_world = &world.machines[1];
        assert_eq!(box_world.name.as_deref(), Some("box"));
        assert!(!box_world.connected());
        assert_eq!(
            box_world.info.as_ref().unwrap().connection,
            Connection::NeedsLogin
        );
        assert_eq!(box_world.info.as_ref().unwrap().why, "password");
        assert_eq!(box_world.pane_count(), 1);
        assert_eq!(world.pane("box/t4").unwrap().address, "box/t4");
        assert!(world.pane("t99").is_none());
    }

    #[test]
    fn agent_names_follow_the_shared_table() {
        assert_eq!(agent_for_app("Claude-Code"), Some("claude"));
        assert_eq!(agent_for_app("cursor-agent"), Some("cursor"));
        assert_eq!(agent_for_app(" pi "), Some("pi"));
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
