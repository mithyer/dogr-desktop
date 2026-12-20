//! Builders of the library's world for the tests of the window's own rules.
//!
//! One machine is "this computer" (the host of the connection); the others are proxied, as `machine.add` makes them. Every
//! builder takes the machine's short name (`this`, `box`) and makes the ids from it, so a test reads the same as before the
//! window used the library's types. Nothing here is real data.
// TEST:world_view::tests (crates/dogr-app/src/world_view.rs) is the first user of these builders.
use std::collections::BTreeMap;

use dogr_hc::facts::AgentStatus;
use dogr_hc::feed::FLOAT_LABEL;
use dogr_shell::{
    Activity, ActivityState, BackendInfo, BackendKind, LinkState, Machine, MachineId, Origin, Pane,
    PaneId, ScopedMachineId, Size, SizeOwner, Tab, TabId, Workspace, WorkspaceId, World,
};

use crate::identity;

/// The id of a machine of the window's connection.
///
/// # Parameters
/// - `name`: the machine's short name; it is also the machine's own id text.
pub fn machine_id(name: &str) -> ScopedMachineId {
    ScopedMachineId::new(identity::connection_id(), MachineId::new(name))
}

/// The key text of a machine.
///
/// # Parameters
/// - `name`: the machine's short name.
pub fn machine_key(name: &str) -> String {
    identity::machine_key(&machine_id(name))
}

/// The key text of a pane.
///
/// # Parameters
/// - `machine`: the machine's short name.
/// - `native`: the core's address of the terminal (`t7`, `box/t7`).
pub fn pane_key(machine: &str, native: &str) -> String {
    identity::pane_key_in(&machine_key(machine), native)
}

/// A pane of a machine.
///
/// # Parameters
/// - `machine`: the machine's short name.
/// - `native`: the core's address of the terminal.
/// - `agent`: the program that runs in it (`claude`, `pi`) or `shell` for a plain shell.
/// - `status`: what the program says it is doing; read only when `agent` names a program.
/// - `cwd`: the folder it is in.
pub fn pane(machine: &str, native: &str, agent: &str, status: AgentStatus, cwd: &str) -> Pane {
    let shell = agent == dogr_hc::facts::SHELL_AGENT;
    let state = match status {
        AgentStatus::Idle => ActivityState::Idle,
        AgentStatus::Working => ActivityState::Working,
        AgentStatus::Blocked => ActivityState::Blocked,
        AgentStatus::Done => ActivityState::Done,
        AgentStatus::Unknown => ActivityState::Unknown,
    };
    Pane {
        id: PaneId::new(machine_id(machine), native),
        name: None,
        title: None,
        cwd: (!cwd.is_empty()).then(|| cwd.to_owned()),
        program: (!shell).then(|| agent.to_owned()),
        foreground: None,
        activity: Activity {
            state: if shell { ActivityState::Unknown } else { state },
            failed: false,
            since: None,
            turn: None,
        },
        size: Some(Size { cols: 80, rows: 24 }),
        size_owner: SizeOwner::Unknown,
        exited: None,
        labels: BTreeMap::new(),
    }
}

/// An unplaced pane that carries the float label.
///
/// # Parameters
/// - `machine`: the machine's short name.
/// - `native`: the core's address of the terminal.
/// - `owner`: the label's value (empty: not a floating terminal).
pub fn float_pane(machine: &str, native: &str, owner: &str) -> Pane {
    let mut p = pane(machine, native, "shell", AgentStatus::Unknown, "/tmp");
    p.labels.insert(FLOAT_LABEL.to_owned(), owner.to_owned());
    p
}

/// A tab with panes. The tab's workspace is the implicit one of the first pane's machine; call [`space`] to place it.
///
/// # Parameters
/// - `id`: the tab's own id text.
/// - `panes`: its panes.
pub fn tab(id: &str, panes: Vec<Pane>) -> Tab {
    // The workspace id is a placeholder; `space` rewrites it so that a tab always belongs to the space that holds it.
    let machine = panes
        .first()
        .map_or_else(|| machine_id("this"), |p| p.id.0.machine.clone());
    Tab {
        id: TabId::new(WorkspaceId::new(machine, ""), id),
        name: None,
        label: id.to_owned(),
        panes,
        layout: None,
    }
}

/// A workspace with tabs, named by its id until a test sets a name.
///
/// # Parameters
/// - `id`: the space's own id text.
/// - `folder`: the folder it was made in, or empty.
/// - `tabs`: its tabs.
pub fn space(id: &str, folder: &str, mut tabs: Vec<Tab>) -> Workspace {
    let machine = tabs
        .first()
        .map_or_else(|| machine_id("this"), |t| t.id.workspace.0.machine.clone());
    let workspace = WorkspaceId::new(machine, id);
    for tab in &mut tabs {
        tab.id.workspace = workspace.clone();
    }
    Workspace {
        id: workspace,
        name: None,
        label: id.to_owned(),
        implicit: false,
        folder: (!folder.is_empty()).then(|| folder.to_owned()),
        tabs,
    }
}

/// The machine of a test with its spaces; `origin` tells this computer from an added one.
fn machine_with(name: &str, origin: Origin, mut spaces: Vec<Workspace>) -> Machine {
    let id = machine_id(name);
    // Every id below the machine carries the machine; rewrite what the builders guessed.
    for space in &mut spaces {
        space.id = WorkspaceId::new(id.clone(), space.id.0.native.clone());
        for tab in &mut space.tabs {
            tab.id = TabId::new(space.id.clone(), tab.id.native.clone());
        }
    }
    Machine {
        id,
        name: name.to_owned(),
        host: None,
        origin,
        route: None,
        link: LinkState::Connected,
        link_detail: None,
        version: None,
        temporary: false,
        workspaces: spaces,
        unplaced: Vec::new(),
    }
}

/// This computer (the host of the connection) with its spaces.
///
/// # Parameters
/// - `name`: its short name.
/// - `spaces`: its spaces.
pub fn machine(name: &str, spaces: Vec<Workspace>) -> Machine {
    machine_with(name, Origin::Host, spaces)
}

/// An added machine (reached through the core) with its spaces.
///
/// # Parameters
/// - `name`: its short name.
/// - `spaces`: its spaces.
pub fn machine_on(name: &str, spaces: Vec<Workspace>) -> Machine {
    machine_with(name, Origin::Proxied, spaces)
}

/// A world of machines.
///
/// # Parameters
/// - `machines`: the machines, this computer first.
pub fn world(machines: Vec<Machine>) -> World {
    World::new(
        1,
        1,
        BackendInfo {
            kind: BackendKind::Herdr,
            version: "0.0.0-test".to_owned(),
            generation: Some(1),
            revision: None,
            capabilities: Vec::new(),
        },
        machines,
    )
}
