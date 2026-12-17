//! The window's one way to reach a backend: a [`Handle`] for every connection, and the one place that turns a pane of the
//! library's world into the [`Terminal`] a handle is asked about.
//!
//! The window used to know two kinds of connection: the herdr-core `Connection` and the `RexLive` of each Rex server, and
//! every screen asked "is this a Rex pane?" before it chose a call. The library has one trait for what both do
//! (`dogr_shell::commands::Terminals`, which extends `Live`), so the window keeps one handle per connection, finds it by
//! the connection id every machine and pane already carries, and asks it. A feature that only one backend has is asked
//! with `Terminals::supports` or `BackendInfo::supports`, never by the name of the backend (see
//! `docs/dogr-shell-adoption.md`).
//!
//! This module has no GPUI code, so the rules here are unit tested without a window.
// TEST:backend::tests (this file)
use std::collections::HashMap;
use std::sync::Arc;

use dogr_hc::link;
use dogr_shell::commands::Terminals;
use dogr_shell::herdr::{Connection, HerdrLive};
use dogr_shell::live::{Route, StartSupport, Terminal};
use dogr_shell::{BackendKind, ConnectionId, Origin, PaneId, ScopedMachineId, World};

/// What the window holds for one connection: the calls both backends answer, as the library's trait object.
pub type Handle = Arc<dyn Terminals>;

/// The open connections of the window by the connection id that their machines and panes carry (`ScopedMachineId::connection`).
///
/// It is generic over the held value only so that the rules of finding and replacing can be tested without a backend; the
/// window uses [`Handles`].
#[derive(Debug)]
pub struct Registry<T> {
    /// The held values by connection id.
    by_connection: HashMap<ConnectionId, T>,
}

/// The window's registry: one [`Handle`] for each open connection (the core's, and one for each Rex server that is linked).
pub type Handles = Registry<Handle>;

impl<T> Default for Registry<T> {
    /// An empty registry.
    fn default() -> Self {
        Self {
            by_connection: HashMap::new(),
        }
    }
}

impl<T: Clone> Registry<T> {
    /// An empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Holds a connection's value, replacing what the id had (a connection that was opened again).
    ///
    /// # Parameters
    /// - `id`: the connection id.
    /// - `value`: what to hold for it.
    pub fn insert(&mut self, id: ConnectionId, value: T) {
        self.by_connection.insert(id, value);
    }

    /// Lets go of a connection's value (the connection was lost, replaced or removed).
    ///
    /// # Parameters
    /// - `id`: the connection id.
    pub fn remove(&mut self, id: &ConnectionId) {
        self.by_connection.remove(id);
    }

    /// The value of a connection.
    ///
    /// # Parameters
    /// - `id`: the connection id.
    ///
    /// # Returns
    /// `None` while the connection is not open.
    pub fn get(&self, id: &ConnectionId) -> Option<T> {
        self.by_connection.get(id).cloned()
    }

    /// The value of the connection a machine was read from.
    ///
    /// # Parameters
    /// - `machine`: the machine's id.
    ///
    /// # Returns
    /// `None` while the machine's connection is not open.
    pub fn of_machine(&self, machine: &ScopedMachineId) -> Option<T> {
        self.get(&machine.connection)
    }

    /// The value of the connection a pane was read from.
    ///
    /// # Parameters
    /// - `pane`: the pane's id.
    ///
    /// # Returns
    /// `None` while the pane's connection is not open.
    pub fn of_pane(&self, pane: &PaneId) -> Option<T> {
        self.of_machine(&pane.0.machine)
    }

    /// Every held connection with its value, for a look that asks all of them (the folder questions of macOS, see
    /// `ui/access_area.rs`).
    ///
    /// # Returns
    /// The pairs ordered by connection id, so that the order never depends on the map's hashing.
    // TEST:backend::tests[every_connection_is_listed_in_the_order_of_its_id]
    pub fn entries(&self) -> Vec<(ConnectionId, T)> {
        let mut all: Vec<(ConnectionId, T)> = self
            .by_connection
            .iter()
            .map(|(id, value)| (id.clone(), value.clone()))
            .collect();
        all.sort_by(|a, b| a.0.cmp(&b.0));
        all
    }

    /// How many connections are held.
    pub fn len(&self) -> usize {
        self.by_connection.len()
    }

    /// Whether no connection is held.
    pub fn is_empty(&self) -> bool {
        self.by_connection.is_empty()
    }
}

impl Registry<Handle> {
    /// The handle of a pane's connection and the terminal to ask it about, in one step, so no screen builds the address of a
    /// terminal itself.
    ///
    /// # Parameters
    /// - `world`: the world the pane is in (the window's own, with every connection's machines).
    /// - `pane`: the pane's id.
    ///
    /// # Returns
    /// `None` while the pane's connection is not open, or when the pane has no address on its backend (see [`terminal_of`]).
    // TEST:backend::tests[a_pane_is_found_with_the_handle_of_its_connection]
    pub fn terminal(&self, world: &World, pane: &PaneId) -> Option<(Handle, Terminal)> {
        let handle = self.of_pane(pane)?;
        let terminal = terminal_of(handle.kind(), world, pane)?;
        Some((handle, terminal))
    }

    /// Whether the backend of a machine's connection arranges its terminals itself (a Rex server): a split, a swap or a
    /// divider is then a call to it, and the backend decides which windows exist. It is the library's `layout` command, asked
    /// of the connection (never of its name).
    ///
    /// # Parameters
    /// - `machine`: the machine's id.
    ///
    /// # Returns
    /// `false` while the connection is not open, and for a backend whose layout is a document the window writes itself.
    // TEST:tests/rex_live.rs[rex_layout_edits_go_through_the_window_calls] (a scratch Rex server; run with --ignored)
    pub fn arranges(&self, machine: &ScopedMachineId) -> bool {
        self.of_machine(machine)
            .is_some_and(|handle| crate::layout_io::can_edit(handle.as_ref()))
    }

    /// Which fields of a start the backend of a machine's connection applies (a program, a folder, labels, an environment,
    /// keep).
    ///
    /// # Parameters
    /// - `machine`: the machine's id.
    ///
    /// # Returns
    /// `None` while the connection is not open.
    pub fn start_support(&self, machine: &ScopedMachineId) -> Option<StartSupport> {
        self.of_machine(machine)
            .map(|handle| handle.start_support())
    }
}

/// Which backend a machine belongs to, told by the id the window gave its connection when it opened it (a Rex server's
/// connection carries the prefix of [`crate::rex_hosts`], a dogr-backend's the prefix of [`crate::dgrn_hosts`]; every other
/// machine is read through the herdr-core connection).
///
/// This is for what the person reads: the program's name on a machine card and the sentence that says who forgets a
/// machine. What a backend can do is asked with `Terminals::supports` or `StartSupport`, never with this: the answer is
/// there before the connection is open and after it is lost, which is when a card is still drawn.
///
/// # Parameters
/// - `machine`: the machine's id.
// TEST:backend::tests[a_machine_belongs_to_the_backend_of_its_connection]
pub fn kind_of(machine: &ScopedMachineId) -> BackendKind {
    if crate::rex_hosts::is_rex(machine) {
        BackendKind::Rex
    } else if crate::dgrn_hosts::is_dgrn(machine) {
        BackendKind::DogrBackend
    } else {
        BackendKind::Herdr
    }
}

/// The address of a pane on its backend.
///
/// A herdr-core terminal is its pane, and so is a dogr-backend's (it speaks the same protocol, `BackendKind::speaks_herdr`).
/// A Rex terminal is a block of a session and every call on it needs the session too: the session is the workspace the pane
/// is in (`dogr_shell::rex::mapping`: a workspace is a session, a pane is a block).
///
/// # Parameters
/// - `kind`: the backend of the pane's connection.
/// - `world`: the world the pane is in.
/// - `pane`: the pane's id.
///
/// # Returns
/// `None` for a Rex pane that is in no workspace (a block no window shows), and for a backend this window does not know.
// TEST:backend::tests[a_herdr_terminal_is_its_pane, a_dogr_backend_terminal_is_its_pane, a_rex_terminal_is_a_block_of_the_session_that_holds_it, a_rex_pane_in_no_space_has_no_terminal]
pub fn terminal_of(kind: BackendKind, world: &World, pane: &PaneId) -> Option<Terminal> {
    match kind {
        BackendKind::Herdr | BackendKind::DogrBackend => Some(Terminal::Herdr(pane.clone())),
        BackendKind::Rex => {
            let machine = world.machines.iter().find(|m| m.id == pane.0.machine)?;
            let workspace = machine
                .workspaces
                .iter()
                .find(|w| w.tabs.iter().any(|t| t.panes.iter().any(|p| p.id == *pane)))?;
            Some(Terminal::Rex {
                session: workspace.id.0.native.clone(),
                block: pane.0.native.clone(),
            })
        }
        // `BackendKind` may gain members; a window that does not know one cannot address its terminals.
        _ => None,
    }
}

/// The pane a started terminal shows up as in the window's world: the inverse of [`terminal_of`] for a terminal that was
/// just started.
///
/// A herdr-core terminal is its pane. A Rex terminal is a block, and its pane is the block on the machine it was started on.
///
/// # Parameters
/// - `terminal`: what `Terminals::run` returned.
/// - `machine`: the machine it was started on.
///
/// # Returns
/// `None` for a kind of terminal this window does not know.
// TEST:backend::tests[a_started_terminal_is_found_as_a_pane]
pub fn pane_of(terminal: &Terminal, machine: &ScopedMachineId) -> Option<PaneId> {
    match terminal {
        Terminal::Herdr(pane) => Some(pane.clone()),
        Terminal::Rex { block, .. } => Some(PaneId::new(machine.clone(), block.clone())),
        // `Terminal` may gain members; a window that does not know one cannot show it.
        _ => None,
    }
}

/// The handle of the core the window runs on, made from the connection the window already holds.
///
/// # Parameters
/// - `connection`: the open connection to the core (cloned: the handle and the window use the same channel).
/// - `first`: the first world, which names the machine the core runs on.
///
/// # Returns
/// The handle, or the text of why there is none (the core reports no machine of its own).
// TEST:backend::tests[the_core_handle_needs_the_machine_the_core_runs_on]
pub fn core_handle(connection: &Connection, first: &World) -> Result<Arc<HerdrLive>, String> {
    herdr_handle(connection, link::connection_id(), first)
}

/// The handle of a core of the herdr family that is reached through its own `connect` process on this computer: herdr-core
/// ([`core_handle`]) and each dogr-backend of the person's list. The handle's kind is the connection's (a connection made
/// with `link::connect_as(.., BackendKind::DogrBackend)` answers as one).
///
/// # Parameters
/// - `connection`: the open connection (cloned: the handle and the window use the same channel).
/// - `id`: the connection id the core's worlds carry.
/// - `first`: the core's first world, which names the machine the core runs on.
///
/// # Returns
/// The handle, or the text of why there is none (the world has no machine of this connection that is the host).
// TEST:backend::tests[the_core_handle_needs_the_machine_the_core_runs_on]
pub fn herdr_handle(
    connection: &Connection,
    id: ConnectionId,
    first: &World,
) -> Result<Arc<HerdrLive>, String> {
    let host = host_machine(first, &id)
        .ok_or_else(|| "the core reports no machine of its own".to_owned())?;
    Ok(Arc::new(HerdrLive::with_host(
        connection.clone(),
        id,
        host,
        Route::UNIX_SOCKET,
    )))
}

/// The machine the core of a connection runs on.
///
/// # Parameters
/// - `world`: a world of that connection.
/// - `connection`: the connection's id.
pub(crate) fn host_machine(world: &World, connection: &ConnectionId) -> Option<ScopedMachineId> {
    world
        .machines
        .iter()
        .find(|m| m.origin == Origin::Host && &m.id.connection == connection)
        .map(|m| m.id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing as t;
    use dogr_hc::facts::AgentStatus;
    use dogr_shell::MachineId;

    /// A world with one space of one tab of one pane on `box`.
    fn world_with_pane() -> (World, PaneId) {
        let pane = t::pane("box", "b1", "shell", AgentStatus::Unknown, "/tmp");
        let id = pane.id.clone();
        let world = t::world(vec![t::machine(
            "box",
            vec![t::space("s1", "/tmp", vec![t::tab("tab1", vec![pane])])],
        )]);
        (world, id)
    }

    #[test]
    fn a_herdr_terminal_is_its_pane() {
        let (world, pane) = world_with_pane();
        assert_eq!(
            terminal_of(BackendKind::Herdr, &world, &pane),
            Some(Terminal::Herdr(pane))
        );
    }

    /// A dogr-backend speaks the herdr protocol: its terminal is its pane, as for herdr-core.
    // TEST:backend::tests[a_dogr_backend_terminal_is_its_pane]
    #[test]
    fn a_dogr_backend_terminal_is_its_pane() {
        let (world, pane) = world_with_pane();
        assert_eq!(
            terminal_of(BackendKind::DogrBackend, &world, &pane),
            Some(Terminal::Herdr(pane))
        );
    }

    #[test]
    fn a_rex_terminal_is_a_block_of_the_session_that_holds_it() {
        let (world, pane) = world_with_pane();
        assert_eq!(
            terminal_of(BackendKind::Rex, &world, &pane),
            Some(Terminal::Rex {
                session: "s1".to_owned(),
                block: "b1".to_owned()
            })
        );
    }

    #[test]
    fn a_rex_pane_in_no_space_has_no_terminal() {
        let (_, pane) = world_with_pane();
        // A world that no longer lists the pane (the block closed, or no window shows it).
        let empty = t::world(vec![t::machine("box", Vec::new())]);
        assert_eq!(terminal_of(BackendKind::Rex, &empty, &pane), None);
        // A herdr-core terminal needs no space: the pane is its whole address.
        assert!(terminal_of(BackendKind::Herdr, &empty, &pane).is_some());
    }

    #[test]
    fn a_machine_belongs_to_the_backend_of_its_connection() {
        assert_eq!(kind_of(&t::machine_id("box")), BackendKind::Herdr);
        let rex = ScopedMachineId::new(ConnectionId::new("rex-abc"), MachineId::new("studio"));
        assert_eq!(kind_of(&rex), BackendKind::Rex);
        let dgrn = ScopedMachineId::new(ConnectionId::new("dgrn-abc"), MachineId::new("studio"));
        assert_eq!(kind_of(&dgrn), BackendKind::DogrBackend);
    }

    #[test]
    fn a_pane_is_found_with_the_handle_of_its_connection() {
        let (_, pane) = world_with_pane();
        let mut registry: Registry<u8> = Registry::new();
        assert!(registry.of_pane(&pane).is_none());
        registry.insert(pane.0.machine.connection.clone(), 7);
        assert_eq!(registry.of_pane(&pane), Some(7));
        assert_eq!(registry.of_machine(&pane.0.machine), Some(7));
        // A connection that is opened again replaces what it had.
        registry.insert(pane.0.machine.connection.clone(), 8);
        assert_eq!(registry.get(&pane.0.machine.connection), Some(8));
        assert_eq!(registry.len(), 1);
        // A lost connection leaves no handle behind.
        registry.remove(&pane.0.machine.connection);
        assert!(registry.is_empty());
        assert!(registry.of_pane(&pane).is_none());
    }

    #[test]
    fn every_connection_is_listed_in_the_order_of_its_id() {
        let mut registry: Registry<u8> = Registry::new();
        assert!(registry.entries().is_empty());
        for (id, value) in [("rex-b", 2), ("dgrn-a", 1), ("rex-c", 3)] {
            registry.insert(ConnectionId::new(id), value);
        }
        let listed: Vec<(String, u8)> = registry
            .entries()
            .into_iter()
            .map(|(id, value)| (id.as_str().to_owned(), value))
            .collect();
        assert_eq!(
            listed,
            [
                ("dgrn-a".to_owned(), 1),
                ("rex-b".to_owned(), 2),
                ("rex-c".to_owned(), 3)
            ]
        );
    }

    #[test]
    fn the_core_handle_needs_the_machine_the_core_runs_on() {
        let (world, _) = world_with_pane();
        let id = link::connection_id();
        assert_eq!(
            host_machine(&world, &id),
            Some(t::machine_id("box")),
            "the first machine of a test world is the host of the connection"
        );
        // A world of another connection has no host for this one.
        assert_eq!(host_machine(&world, &ConnectionId::new("rex-other")), None);
        // Only the host counts: a machine added through the core is not the machine the core runs on.
        let added = t::world(vec![t::machine_on("far", Vec::new())]);
        assert_eq!(host_machine(&added, &id), None);
    }

    #[test]
    fn a_started_terminal_is_found_as_a_pane() {
        let machine = ScopedMachineId::new(ConnectionId::new("c"), MachineId::new("box"));
        let herdr = PaneId::new(machine.clone(), "t1");
        assert_eq!(
            pane_of(&Terminal::Herdr(herdr.clone()), &machine),
            Some(herdr)
        );
        // A Rex block is the pane; the session is not part of the pane's id.
        let rex = Terminal::Rex {
            session: "s1".into(),
            block: "b7".into(),
        };
        assert_eq!(
            pane_of(&rex, &machine),
            Some(PaneId::new(machine.clone(), "b7"))
        );
    }
}
