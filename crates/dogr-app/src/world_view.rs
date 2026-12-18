//! Small reading helpers over the library's world, for the screens.
//!
//! The window uses the library's types (`World`, `Machine`, `Workspace`, `Tab`, `Pane`) directly. What the screens need on
//! top of them is a handful of short answers: the key text of a machine or a pane, whether a machine is this computer, how
//! many panes a space holds, which floating terminals are alive. Each is one small method on an extension trait here, so no
//! screen copies the rule and no second world type exists.
//!
//! Keys: a machine or a pane is named by its key text ([`crate::identity`]) everywhere in the window: in the saved file, in
//! the memories and in the screens' state. A pane's address (`t7`, `box/t7`) is only the core's own word for it
//! ([`PaneId`]'s native part).
// TEST:world_view::tests (this file)
use dogr_hc::facts::PaneFacts;
use dogr_hc::feed::FLOAT_LABEL;
use dogr_shell::herdr::DocumentSnapshot;
use dogr_shell::{
    BackendInfo, BackendKind, LinkState, Machine, Origin, Pane, RouteKind, Tab, Workspace, World,
};

use crate::backend;
use crate::identity;

/// What the window reads off a machine of the library's world.
pub trait MachineView {
    /// The machine's key text ([`identity::machine_key`]).
    fn key(&self) -> String;

    /// Whether `key` is this machine's key, without building the text (asked for every pane of every redraw).
    ///
    /// # Parameters
    /// - `key`: a machine key.
    fn key_is(&self, key: &str) -> bool;

    /// Whether this is the host machine of a herdr-core record of this computer (a core of the kind the window starts
    /// terminals for with the window's own shell). Like any other card it keeps a link state, a retry and a forget button
    /// (every core is a record the person can add and remove); only the shell that a new terminal gets depends on it.
    fn is_this_computer(&self) -> bool;

    /// Whether the machine is the computer this window runs on, as far as a card SAYS so (its route text and picture).
    ///
    /// This is wider than [`MachineView::is_this_computer`]: the host machine of a dogr-backend core lives on this
    /// computer too (the core is a session of the local `dgrn` program), but its terminals start with the machine's own
    /// shell. Use this one for words and pictures, and to tell WHERE a terminal's files are (its folder and the files it
    /// names are on this computer's disk, so a Cmd-click opens them and a picture is read from the disk); never to
    /// decide what a machine may do.
    // TEST:world_view::tests[a_dogr_backend_machine_connects_when_its_core_answers]
    fn is_on_this_computer(&self) -> bool;

    /// Whether the machine answers (every machine is asked, the ones of this computer too: a core can be off).
    fn connected(&self) -> bool;

    /// The name of the terminal service behind the machine, for the label on its card and in its details (what the
    /// person reads; what the service can do is asked of its handle, see [`crate::backend`]).
    fn mux_name(&self) -> &'static str;

    /// The short form of [`MachineView::mux_name`] for the small tag on the machine's card (`hc`, `dgrn`, `Rex`).
    fn mux_tag(&self) -> &'static str;

    /// How many panes the machine's spaces hold (floating terminals are in no space and are not counted).
    fn pane_count(&self) -> usize;

    /// The space with this id (the core's own text for it, local to the machine).
    ///
    /// # Parameters
    /// - `space`: the space's id.
    fn workspace(&self, space: &str) -> Option<&Workspace>;

    /// Every pane of the machine's spaces, space by space and tab by tab (floating terminals are not among them).
    fn panes(&self) -> impl Iterator<Item = &Pane>;

    /// The text the core gave for why the machine is not connected, or empty. Service text: show it as it is.
    fn why(&self) -> &str;

    /// How the machine is reached (an ssh target or a command line), or empty.
    fn target(&self) -> &str;

    /// Whether the target is a command and not an ssh target.
    fn via_command(&self) -> bool;

    /// What the other core calls itself, or empty.
    fn host_name(&self) -> &str;

    /// The core's version on the machine when last seen, or empty.
    fn version_text(&self) -> &str;
}

impl MachineView for Machine {
    fn key(&self) -> String {
        identity::machine_key(&self.id)
    }

    fn key_is(&self, key: &str) -> bool {
        identity::machine_is(&self.id, key)
    }

    fn is_this_computer(&self) -> bool {
        // A Rex server's own machine is also the host of its connection, but it is another computer than this one:
        // only the host of a herdr-core record's connection is this computer; the host of any other connection is
        // connected only while its server answers (even on a socket of this computer, so that a lost server never shows
        // as a machine that is always there).
        self.origin == Origin::Host && crate::dgrn_hosts::is_herdr_connection(&self.id.connection)
    }

    fn is_on_this_computer(&self) -> bool {
        // Only the host machine of a dogr-backend core: a machine added INTO the core (`Origin::Added`) is another computer.
        self.is_this_computer()
            || (self.origin == Origin::Host && crate::dgrn_hosts::is_dgrn(&self.id))
    }

    fn connected(&self) -> bool {
        self.link == LinkState::Connected
    }

    fn mux_name(&self) -> &'static str {
        crate::version_note::program_name(backend::kind_of(&self.id))
    }

    fn mux_tag(&self) -> &'static str {
        crate::version_note::program_tag(backend::kind_of(&self.id))
    }

    fn pane_count(&self) -> usize {
        self.workspaces.iter().map(WorkspaceView::pane_count).sum()
    }

    fn workspace(&self, space: &str) -> Option<&Workspace> {
        self.workspaces.iter().find(|w| w.space_id() == space)
    }

    fn panes(&self) -> impl Iterator<Item = &Pane> {
        self.workspaces
            .iter()
            .flat_map(|w| w.tabs.iter())
            .flat_map(|t| t.panes.iter())
    }

    fn why(&self) -> &str {
        self.link_detail.as_deref().unwrap_or_default()
    }

    fn target(&self) -> &str {
        self.route.as_ref().map_or("", |r| r.target.as_str())
    }

    fn via_command(&self) -> bool {
        self.route
            .as_ref()
            .is_some_and(|r| r.kind == RouteKind::Command)
    }

    fn host_name(&self) -> &str {
        self.host.as_deref().unwrap_or_default()
    }

    fn version_text(&self) -> &str {
        self.version.as_deref().unwrap_or_default()
    }
}

/// What the window reads off a space (the library's workspace).
pub trait WorkspaceView {
    /// The core's own id text of the space (`herdr-core` for the implicit one); a space is named by it inside its machine.
    fn space_id(&self) -> &str;

    /// Whether a person named the space (the derived label is not a name).
    fn named(&self) -> bool;

    /// The folder the space was made in, or empty.
    fn folder_text(&self) -> &str;

    /// How many panes the space holds.
    fn pane_count(&self) -> usize;

    /// Every pane of the space, tab by tab.
    fn panes(&self) -> impl Iterator<Item = &Pane>;

    /// Whether the space holds the pane with this key.
    ///
    /// # Parameters
    /// - `key`: a pane key.
    fn has_pane(&self, key: &str) -> bool;
}

impl WorkspaceView for Workspace {
    fn space_id(&self) -> &str {
        self.id.0.native.as_str()
    }

    fn named(&self) -> bool {
        self.name.is_some()
    }

    fn folder_text(&self) -> &str {
        self.folder.as_deref().unwrap_or_default()
    }

    fn pane_count(&self) -> usize {
        self.tabs.iter().map(|t| t.panes.len()).sum()
    }

    fn panes(&self) -> impl Iterator<Item = &Pane> {
        self.tabs.iter().flat_map(|t| t.panes.iter())
    }

    fn has_pane(&self, key: &str) -> bool {
        self.panes().any(|p| p.key_is(key))
    }
}

/// What the window reads off a tab.
pub trait TabView {
    /// The core's own id text of the tab; a tab is named by it inside its space.
    fn tab_id(&self) -> &str;

    /// Whether a person named the tab (the derived label is not a name).
    fn named(&self) -> bool;
}

impl TabView for Tab {
    fn tab_id(&self) -> &str {
        self.id.native.as_str()
    }

    fn named(&self) -> bool {
        self.name.is_some()
    }
}

/// What the window reads off a pane.
pub trait PaneView {
    /// The pane's key text ([`identity::pane_key`]).
    fn key(&self) -> String;

    /// Whether `key` is this pane's key, without building the text.
    ///
    /// # Parameters
    /// - `key`: a pane key.
    fn key_is(&self, key: &str) -> bool;

    /// The facts a screen reads: agent, status, folder, names, size.
    fn facts(&self) -> PaneFacts<'_>;
}

impl PaneView for Pane {
    fn key(&self) -> String {
        identity::pane_key(&self.id)
    }

    fn key_is(&self, key: &str) -> bool {
        identity::pane_is(&self.id, key)
    }

    fn facts(&self) -> PaneFacts<'_> {
        PaneFacts::of(self)
    }
}

/// A floating terminal: a pane that is in no space.
#[derive(Clone, Copy, Debug)]
pub struct Floating<'a> {
    /// The terminal, as a pane (its folder and program).
    pub pane: &'a Pane,
    /// The value of the float label: the process number of the app that made it.
    pub owner: &'a str,
}

/// A world with no machine, for a window that has not heard from the core yet.
pub fn empty_world() -> World {
    World::new(
        0,
        0,
        BackendInfo {
            kind: BackendKind::Herdr,
            version: String::new(),
            generation: None,
            revision: None,
            capabilities: Vec::new(),
        },
        Vec::new(),
    )
}

/// Layout documents that have not been read yet: no machine, no document. Nothing is written on top of it.
pub fn no_documents() -> DocumentSnapshot {
    DocumentSnapshot {
        epoch: 0,
        seq: 0,
        entries: Vec::new(),
    }
}

/// What the window reads off the whole world.
pub trait WorldView {
    /// The machine with this key.
    ///
    /// # Parameters
    /// - `key`: a machine key.
    fn machine(&self, key: &str) -> Option<&Machine>;

    /// The pane of a space with this key, if it is still there (a floating terminal is not found; see [`Self::float`]).
    ///
    /// # Parameters
    /// - `key`: a pane key.
    fn pane(&self, key: &str) -> Option<&Pane>;

    /// The live floating terminals of every machine: the unplaced panes that carry the float label with a value.
    fn floats(&self) -> Vec<Floating<'_>>;

    /// The floating terminal with this key, if it is still alive.
    ///
    /// # Parameters
    /// - `key`: a pane key.
    fn float(&self, key: &str) -> Option<Floating<'_>>;

    /// The terminal with this key wherever it is (in a space, or floating) and the machine it runs on.
    ///
    /// # Parameters
    /// - `key`: a pane key.
    fn terminal(&self, key: &str) -> Option<(&Machine, &Pane)>;
}

impl WorldView for World {
    fn machine(&self, key: &str) -> Option<&Machine> {
        self.machines.iter().find(|m| m.key_is(key))
    }

    fn pane(&self, key: &str) -> Option<&Pane> {
        self.machines
            .iter()
            .flat_map(|m| m.workspaces.iter())
            .flat_map(|w| w.tabs.iter())
            .flat_map(|t| t.panes.iter())
            .find(|p| p.key_is(key))
    }

    fn floats(&self) -> Vec<Floating<'_>> {
        self.machines
            .iter()
            .flat_map(|m| m.unplaced.iter())
            .filter_map(float_of)
            .collect()
    }

    fn float(&self, key: &str) -> Option<Floating<'_>> {
        self.machines
            .iter()
            .flat_map(|m| m.unplaced.iter())
            .find(|p| p.key_is(key))
            .and_then(float_of)
    }

    fn terminal(&self, key: &str) -> Option<(&Machine, &Pane)> {
        self.machines.iter().find_map(|machine| {
            machine
                .workspaces
                .iter()
                .flat_map(|w| w.tabs.iter())
                .flat_map(|t| t.panes.iter())
                .chain(machine.unplaced.iter())
                .find(|p| p.key_is(key))
                .map(|pane| (machine, pane))
        })
    }
}

/// The floating terminal an unplaced pane is, when it carries the float label with a value.
///
/// # Parameters
/// - `pane`: an unplaced pane.
fn float_of(pane: &Pane) -> Option<Floating<'_>> {
    pane.has_label(FLOAT_LABEL).then(|| Floating {
        pane,
        owner: pane.labels.get(FLOAT_LABEL).map_or("", String::as_str),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing as t;
    use dogr_hc::facts::AgentStatus;

    /// The host machine of a herdr-core is this computer, and like every other machine it is connected only while its
    /// core answers (a core can be off, or its program missing).
    #[test]
    fn this_computer_is_the_host_and_connected_while_its_core_answers() {
        let mut this = t::machine("this", vec![]);
        this.link = LinkState::Unreachable;
        assert!(this.is_this_computer());
        assert!(!this.connected());
        this.link = LinkState::Connected;
        assert!(this.connected());
        let mut away = t::machine_on("box", vec![]);
        assert!(!away.is_this_computer());
        assert!(away.connected());
        away.link = LinkState::NeedsLogin;
        away.link_detail = Some("password".to_owned());
        assert!(!away.connected());
        assert_eq!(away.why(), "password");
        assert_eq!(away.target(), "");
    }

    #[test]
    // TEST:rex_hosts::tests[a_machine_is_told_by_its_connection]
    fn a_rex_server_is_another_computer_that_connects_when_it_answers() {
        let mut rex = t::machine("rex", vec![]);
        rex.id.connection = dogr_shell::ConnectionId::new("rex-abc");
        // Its origin is the host of its own connection, as the library's Rex adapter reports it.
        assert_eq!(rex.origin, Origin::Host);
        assert!(!rex.is_this_computer());
        assert_eq!(rex.mux_name(), "Rex");
        assert_eq!(rex.mux_tag(), "Rex");
        assert_eq!(t::machine("this", vec![]).mux_name(), "herdr-core");
        rex.link = LinkState::Connected;
        assert!(rex.connected());
        rex.link = LinkState::Unreachable;
        assert!(!rex.connected());
    }

    /// The host machine of a dogr-backend core is not "this computer" for the window's own rules (the core of the window is),
    /// so its card keeps a link state, a retry and a forget button; it is named by the program it runs on.
    // TEST:dgrn_hosts::tests[a_machine_is_told_by_its_connection]
    #[test]
    fn a_dogr_backend_machine_connects_when_its_core_answers() {
        let mut core = t::machine("here", vec![]);
        core.id.connection = dogr_shell::ConnectionId::new("dgrn-abc");
        assert_eq!(core.origin, Origin::Host);
        assert!(!core.is_this_computer());
        // It runs on this computer all the same, so its card says so (words and picture only).
        assert!(core.is_on_this_computer());
        assert_eq!(core.mux_name(), "dogr-backend");
        assert_eq!(core.mux_tag(), "dgrn");
        core.link = LinkState::Connected;
        assert!(core.connected());
        core.link = LinkState::Unreachable;
        assert!(!core.connected());
    }

    #[test]
    fn a_machine_counts_the_panes_of_its_spaces_only() {
        let mut m = t::machine(
            "this",
            vec![t::space(
                "s1",
                "",
                vec![t::tab(
                    "s1.1",
                    vec![t::pane("this", "t1", "shell", AgentStatus::Idle, "/a")],
                )],
            )],
        );
        m.unplaced.push(t::float_pane("this", "t9", "42"));
        assert_eq!(m.pane_count(), 1);
        assert_eq!(m.workspaces[0].pane_count(), 1);
        assert_eq!(m.workspaces[0].panes().count(), 1);
        assert_eq!(m.panes().count(), 1);
        assert!(m.workspaces[0].has_pane(&t::pane_key("this", "t1")));
        assert!(!m.workspaces[0].has_pane(&t::pane_key("this", "t9")));
    }

    #[test]
    fn the_world_finds_panes_by_key_and_keeps_floats_apart() {
        let mut this = t::machine(
            "this",
            vec![t::space(
                "s1",
                "",
                vec![t::tab(
                    "s1.1",
                    vec![t::pane("this", "t1", "claude", AgentStatus::Working, "/a")],
                )],
            )],
        );
        this.unplaced.push(t::float_pane("this", "t9", "42"));
        // A pane with the label but an empty value is an ordinary pane, not a float.
        this.unplaced.push(t::float_pane("this", "t8", ""));
        let world = t::world(vec![this]);
        let key = t::pane_key("this", "t1");
        let pane = world.pane(&key).expect("the pane is there");
        assert_eq!(pane.facts().status, AgentStatus::Working);
        assert!(world.pane(&t::pane_key("this", "t9")).is_none());
        let floats = world.floats();
        assert_eq!(floats.len(), 1);
        assert_eq!(floats[0].owner, "42");
        assert!(world.float(&t::pane_key("this", "t9")).is_some());
        assert!(world.float(&t::pane_key("this", "t8")).is_none());
        assert!(world.float(&key).is_none());
        assert!(world.machine(&t::machine_key("this")).is_some());
        assert!(world.machine(&t::machine_key("nowhere")).is_none());
        // A space is found by its id on its own machine only.
        let (machine, _) = world
            .terminal(&key)
            .expect("the terminal of a space is found");
        assert!(machine.workspace("s1").is_some());
        assert!(machine.workspace("s2").is_none());
        // A terminal is found wherever it is, with the machine it runs on.
        let (machine, found) = world
            .terminal(&t::pane_key("this", "t9"))
            .expect("a floating terminal is a terminal");
        assert!(machine.key_is(&t::machine_key("this")));
        assert_eq!(found.id.0.native, "t9");
        assert!(world.terminal(&key).is_some());
        assert!(world.terminal(&t::pane_key("this", "t0")).is_none());
    }

    #[test]
    fn the_names_of_spaces_and_tabs_are_told_from_the_derived_labels() {
        let mut space = t::space("s1", "/work", vec![t::tab("s1.1", vec![])]);
        assert!(!space.named());
        assert_eq!(space.space_id(), "s1");
        assert_eq!(space.folder_text(), "/work");
        space.name = Some("mine".to_owned());
        assert!(space.named());
        assert!(!space.tabs[0].named());
        assert_eq!(space.tabs[0].tab_id(), "s1.1");
    }
}
