//! What the main window shows: machines, their spaces, their panes, and which of them is selected.
//!
//! No GPUI and no network here. The data is a [`dogr_hc::world::World`] that the watch of the core keeps up to date;
//! this module adds the selection and its rules, which follow the iPad app (`herdogr-app.md`): a machine has spaces
//! (workspaces) and a space has panes (the agents and shells). Choosing another machine forgets the chosen space and
//! pane; choosing a pane also chooses its space. When the world changes, whatever is still there stays chosen.

use dogr_hc::world::{AgentStatus, MachineWorld, Pane, Space, Tab, World};

/// A machine's key: its name, or the empty string for the machine the core runs on.
pub type MachineKey = String;
/// A space's id (the label value, local to its machine).
pub type SpaceId = String;
/// A pane's key: the terminal's address (`t7`, `box/t7`).
pub type PaneKey = String;

/// The key of a machine of the world.
///
/// # Parameters
/// - `machine`: the machine.
pub fn machine_key(machine: &MachineWorld) -> &str {
    machine.name.as_deref().unwrap_or_default()
}

/// How many panes of a machine wait for the person ("N need you").
///
/// # Parameters
/// - `machine`: the machine.
pub fn attention_count(machine: &MachineWorld) -> usize {
    machine
        .spaces
        .iter()
        .flat_map(Space::panes)
        .filter(|p| p.status == AgentStatus::Blocked)
        .count()
}

/// What is chosen in each column.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    /// The chosen machine.
    pub machine: Option<MachineKey>,
    /// The chosen space of that machine.
    pub space: Option<SpaceId>,
    /// The chosen pane of that space.
    pub pane: Option<PaneKey>,
}

/// All machines and the selection.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Model {
    /// The machines to show, this machine first. Short-lived machines (sandboxes) are left out.
    pub world: World,
    /// What is chosen.
    pub selection: Selection,
}

impl Model {
    /// A model of a world with nothing chosen.
    ///
    /// # Parameters
    /// - `world`: the first world.
    pub fn new(world: World) -> Model {
        let mut model = Model::default();
        model.apply(world);
        model
    }

    /// Takes a new world. What is chosen stays chosen while it exists; a machine, space or pane that went away is
    /// forgotten (with what hangs below it). With nothing chosen the machine the core runs on is chosen, so the window
    /// does not start empty.
    ///
    /// # Parameters
    /// - `world`: the newest world.
    ///
    /// TEST:model::tests[a_changed_world_keeps_what_is_still_there]
    pub fn apply(&mut self, mut world: World) {
        world
            .machines
            .retain(|m| m.info.as_ref().is_none_or(|i| !i.temporary));
        self.world = world;
        let machine_ok = self
            .selection
            .machine
            .as_deref()
            .is_some_and(|k| self.machine(k).is_some());
        if !machine_ok {
            self.selection = Selection {
                machine: self
                    .world
                    .machines
                    .first()
                    .map(|m| machine_key(m).to_owned()),
                space: None,
                pane: None,
            };
            return;
        }
        let space_ok = self.selected_space().is_some();
        if !space_ok {
            self.selection.space = None;
        }
        if self.selected_pane().is_none() {
            self.selection.pane = None;
        }
    }

    /// The machine with this key.
    ///
    /// # Parameters
    /// - `key`: the machine's key (empty for the one the core runs on).
    pub fn machine(&self, key: &str) -> Option<&MachineWorld> {
        self.world.machines.iter().find(|m| machine_key(m) == key)
    }

    /// The chosen machine.
    pub fn selected_machine(&self) -> Option<&MachineWorld> {
        self.machine(self.selection.machine.as_deref()?)
    }

    /// The chosen space.
    pub fn selected_space(&self) -> Option<&Space> {
        let id = self.selection.space.as_deref()?;
        self.selected_machine()?.spaces.iter().find(|s| s.id == id)
    }

    /// The chosen pane.
    pub fn selected_pane(&self) -> Option<&Pane> {
        let address = self.selection.pane.as_deref()?;
        self.selected_machine()?
            .spaces
            .iter()
            .flat_map(Space::panes)
            .find(|p| p.address == address)
    }

    /// The tab group of the chosen pane: the panes that share the terminal column (several panes are drawn as a split
    /// layout, see [`crate::split`]).
    ///
    /// TEST:model::tests[the_chosen_tab_is_the_one_holding_the_chosen_pane]
    pub fn selected_tab(&self) -> Option<&Tab> {
        let address = self.selection.pane.as_deref()?;
        self.selected_space()?
            .tabs
            .iter()
            .find(|t| t.panes.iter().any(|p| p.address == address))
    }

    /// Chooses a machine. Choosing another one forgets the chosen space and pane; choosing the same one changes nothing.
    ///
    /// # Parameters
    /// - `key`: the machine to choose; an unknown key is ignored.
    ///
    /// TEST:model::tests[choosing_another_machine_forgets_space_and_pane]
    pub fn select_machine(&mut self, key: &str) {
        if self.selection.machine.as_deref() == Some(key) || self.machine(key).is_none() {
            return;
        }
        self.selection = Selection {
            machine: Some(key.to_owned()),
            space: None,
            pane: None,
        };
    }

    /// Chooses a space of the chosen machine. The chosen pane stays only if it is in that space.
    ///
    /// # Parameters
    /// - `id`: the space to choose; one that is not in the chosen machine is ignored.
    ///
    /// TEST:model::tests[choosing_a_space_keeps_only_its_own_pane]
    pub fn select_space(&mut self, id: &str) {
        let Some(space) = self
            .selected_machine()
            .and_then(|m| m.spaces.iter().find(|s| s.id == id))
        else {
            return;
        };
        let keep = self
            .selection
            .pane
            .as_deref()
            .filter(|p| space.panes().any(|q| q.address == *p))
            .map(str::to_owned);
        self.selection.space = Some(id.to_owned());
        self.selection.pane = keep;
    }

    /// Chooses a pane of the chosen machine; its space is chosen with it.
    ///
    /// # Parameters
    /// - `address`: the pane to choose; one that is not in the chosen machine is ignored.
    ///
    /// TEST:model::tests[choosing_a_pane_chooses_its_space]
    pub fn select_pane(&mut self, address: &str) {
        let Some(space) = self.selected_machine().and_then(|m| {
            m.spaces
                .iter()
                .find(|s| s.panes().any(|p| p.address == address))
        }) else {
            return;
        };
        self.selection.space = Some(space.id.clone());
        self.selection.pane = Some(address.to_owned());
    }

    /// Chooses the first pane of the chosen machine when no pane is chosen (the window shows a terminal at once).
    ///
    /// # Returns
    /// Whether a pane was chosen now.
    ///
    /// TEST:model::tests[the_first_pane_is_chosen_only_when_none_is]
    pub fn select_first_pane(&mut self) -> bool {
        if self.selection.pane.is_some() {
            return false;
        }
        let first = self
            .selected_machine()
            .and_then(|m| m.spaces.iter().flat_map(Space::panes).next())
            .map(|p| p.address.clone());
        match first {
            Some(address) => {
                self.select_pane(&address);
                true
            }
            None => false,
        }
    }

    /// Every address of a pane in the model (the terminals the window may keep attached).
    pub fn addresses(&self) -> Vec<&str> {
        self.world
            .machines
            .iter()
            .flat_map(|m| m.spaces.iter())
            .flat_map(Space::panes)
            .map(|p| p.address.as_str())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dogr_hc::world::{Connection, MachineInfo, Tab};

    /// A pane with the given address and status.
    fn pane(address: &str, status: AgentStatus) -> Pane {
        Pane {
            address: address.to_owned(),
            agent: "shell",
            status,
            failed: false,
            cwd: String::new(),
            name: String::new(),
            title: String::new(),
            command: String::new(),
            since_ms: 0,
        }
    }

    /// A space holding the panes in one tab.
    fn space(id: &str, panes: Vec<Pane>) -> Space {
        Space {
            id: id.to_owned(),
            label: id.to_owned(),
            named: false,
            folder: String::new(),
            tabs: vec![Tab {
                id: format!("{id}-tab"),
                label: "1".to_owned(),
                named: false,
                panes,
            }],
        }
    }

    /// A machine; `name` `None` is the one the core runs on.
    fn machine(name: Option<&str>, spaces: Vec<Space>) -> MachineWorld {
        MachineWorld {
            name: name.map(str::to_owned),
            display: name.unwrap_or("this").to_owned(),
            info: name.map(|n| MachineInfo {
                name: n.to_owned(),
                host: n.to_owned(),
                target: String::new(),
                version: String::new(),
                connection: Connection::Connected,
                why: String::new(),
                temporary: false,
                via: false,
            }),
            spaces,
        }
    }

    /// Two machines: this one with two spaces, `box` with one.
    fn world() -> World {
        World {
            machines: vec![
                machine(
                    None,
                    vec![
                        space(
                            "sp1",
                            vec![
                                pane("t1", AgentStatus::Working),
                                pane("t2", AgentStatus::Blocked),
                            ],
                        ),
                        space("sp2", vec![pane("t3", AgentStatus::Idle)]),
                    ],
                ),
                machine(
                    Some("box"),
                    vec![space("spb", vec![pane("box/t1", AgentStatus::Done)])],
                ),
            ],
        }
    }

    #[test]
    fn a_new_model_chooses_the_machine_the_core_runs_on() {
        let model = Model::new(world());
        assert_eq!(model.selection.machine.as_deref(), Some(""));
        assert!(model.selection.space.is_none() && model.selection.pane.is_none());
    }

    #[test]
    fn choosing_another_machine_forgets_space_and_pane() {
        let mut model = Model::new(world());
        model.select_pane("t2");
        assert_eq!(model.selection.space.as_deref(), Some("sp1"));
        model.select_machine("box");
        assert_eq!(model.selection.machine.as_deref(), Some("box"));
        assert!(model.selection.space.is_none() && model.selection.pane.is_none());
        // The same machine again, and an unknown one, change nothing.
        model.select_pane("box/t1");
        model.select_machine("box");
        model.select_machine("nowhere");
        assert_eq!(model.selection.pane.as_deref(), Some("box/t1"));
    }

    #[test]
    fn choosing_a_pane_chooses_its_space() {
        let mut model = Model::new(world());
        model.select_pane("t3");
        assert_eq!(model.selection.space.as_deref(), Some("sp2"));
        assert_eq!(
            model.selected_pane().map(|p| p.address.as_str()),
            Some("t3")
        );
        // A pane of another machine is ignored.
        model.select_pane("box/t1");
        assert_eq!(model.selection.pane.as_deref(), Some("t3"));
    }

    #[test]
    fn the_chosen_tab_is_the_one_holding_the_chosen_pane() {
        let mut model = Model::new(world());
        assert!(model.selected_tab().is_none());
        model.select_pane("t2");
        let tab = model.selected_tab().expect("the tab of t2");
        assert_eq!(tab.id, "sp1-tab");
        assert_eq!(tab.panes.len(), 2);
        // Choosing a space that does not hold the pane leaves no pane and so no tab.
        model.select_space("sp2");
        assert!(model.selected_tab().is_none());
    }

    #[test]
    fn choosing_a_space_keeps_only_its_own_pane() {
        let mut model = Model::new(world());
        model.select_pane("t1");
        model.select_space("sp1");
        assert_eq!(model.selection.pane.as_deref(), Some("t1"));
        model.select_space("sp2");
        assert!(model.selection.pane.is_none());
        assert_eq!(model.selection.space.as_deref(), Some("sp2"));
    }

    #[test]
    fn a_changed_world_keeps_what_is_still_there() {
        let mut model = Model::new(world());
        model.select_pane("t2");
        // The pane goes away: its space stays chosen.
        let mut next = world();
        next.machines[0].spaces[0].tabs[0].panes.remove(1);
        model.apply(next);
        assert_eq!(model.selection.space.as_deref(), Some("sp1"));
        assert!(model.selection.pane.is_none());
        // The space goes away too.
        let mut next = world();
        next.machines[0].spaces.remove(0);
        model.apply(next);
        assert!(model.selection.space.is_none());
        // The machine goes away: the first machine is chosen again.
        model.select_machine("box");
        model.apply(World {
            machines: vec![machine(None, vec![])],
        });
        assert_eq!(model.selection.machine.as_deref(), Some(""));
    }

    #[test]
    fn the_first_pane_is_chosen_only_when_none_is() {
        let mut model = Model::new(world());
        assert!(model.select_first_pane());
        assert_eq!(model.selection.pane.as_deref(), Some("t1"));
        model.select_pane("t3");
        assert!(!model.select_first_pane());
        assert_eq!(model.selection.pane.as_deref(), Some("t3"));
        let mut empty = Model::new(World {
            machines: vec![machine(None, vec![])],
        });
        assert!(!empty.select_first_pane());
    }

    #[test]
    fn short_lived_machines_are_left_out() {
        let mut w = world();
        w.machines[1].info.as_mut().unwrap().temporary = true;
        let model = Model::new(w);
        assert_eq!(model.world.machines.len(), 1);
        assert!(model.machine("box").is_none());
    }

    #[test]
    fn attention_counts_the_blocked_panes() {
        let model = Model::new(world());
        assert_eq!(attention_count(&model.world.machines[0]), 1);
        assert_eq!(attention_count(&model.world.machines[1]), 0);
        assert_eq!(model.addresses(), vec!["t1", "t2", "t3", "box/t1"]);
    }
}
