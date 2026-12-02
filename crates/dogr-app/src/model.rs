//! What the main window shows: machines, their spaces, their panes, and which of them is selected.
//!
//! No GPUI and no network here. The data is a [`dogr_hc::world::World`] that the watch of the core keeps up to date;
//! this module adds the selection and its rules, which follow the iPad app (`herdogr-app.md`): a machine has spaces
//! (workspaces) and a space has panes (the agents and shells). Choosing another machine forgets the chosen space and
//! pane; choosing a pane also chooses its space. When the world changes, whatever is still there stays chosen.
//!
//! A group of machines (see [`crate::groups`]) may be chosen as well. While a group is chosen the list of spaces shows the
//! machines of the group together; the chosen machine, space and pane still name ONE pane of ONE machine (space ids repeat
//! between machines, so a space is always chosen together with its machine). The rules follow the iOS app's stage navigator
//! (`StageNavigator.swift`) and its tests (`StageGroupTests`).

use dogr_hc::world::{AgentStatus, MachineWorld, Pane, Space, Tab, World};
use serde::{Deserialize, Serialize};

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

/// What a group opens with: a space of a machine and, when it has one, its first pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pick {
    /// The machine of the space.
    pub machine: MachineKey,
    /// The space.
    pub space: SpaceId,
    /// The pane to choose in it, if the space has one.
    pub pane: Option<PaneKey>,
}

/// What is chosen in each column.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    /// The chosen group of machines (its id), or `None` when the list shows one machine.
    pub group: Option<String>,
    /// The machines of the chosen group now, in its order (empty while no group is chosen); kept up to date by
    /// [`Model::group_changed`].
    pub group_machines: Vec<MachineKey>,
    /// The chosen machine: the one of the chosen pane. With a group of several machines chosen it may be `None`.
    pub machine: Option<MachineKey>,
    /// The chosen space of that machine.
    pub space: Option<SpaceId>,
    /// The chosen pane of that space.
    pub pane: Option<PaneKey>,
}

impl Selection {
    /// What of the selection is kept for the next start (see [`Remembered`]).
    // TEST:model::tests[a_choice_is_remembered_and_matches_itself]
    pub fn remembered(&self) -> Remembered {
        Remembered {
            group: self.group.clone(),
            machine: self.machine.clone(),
            space: self.space.clone(),
            pane: self.pane.clone(),
        }
    }
}

/// The choice that is kept in `workspace.json`, so that the window opens on the pane that was chosen when it was closed.
///
/// A pane is told apart by its terminal address, which the core may hand to another terminal after it restarted; the
/// space it was in is kept too, and a restored pane has to be in that very space (see [`Model::restore`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Remembered {
    /// The chosen group's id, if a group was chosen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// The chosen machine's key (`""` for this computer).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    /// The chosen space's id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space: Option<String>,
    /// The chosen pane's terminal address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane: Option<String>,
}

impl Remembered {
    /// Whether `selection` is this very choice (compared without making a copy, since it is asked every frame).
    ///
    /// # Parameters
    /// - `selection`: the selection to compare.
    // TEST:model::tests[a_choice_is_remembered_and_matches_itself]
    pub fn matches(&self, selection: &Selection) -> bool {
        self.group == selection.group
            && self.machine == selection.machine
            && self.space == selection.space
            && self.pane == selection.pane
    }
}

/// How an attempt to bring a remembered choice back ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Restored {
    /// The choice is back.
    Done,
    /// The machine is not in the world yet, or not connected, or its panes are not listed yet: ask again with the next world.
    Waiting,
    /// The machine answers and its panes are listed, but the pane (or space) is not there any more: forget the choice.
    Gone,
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
        // A chosen group may have no machine chosen (nothing below it is chosen yet): that is not a missing machine.
        if self.selection.machine.is_none() && self.selection.group.is_some() {
            self.selection.space = None;
            self.selection.pane = None;
            return;
        }
        if !machine_ok {
            // The machine is gone. A chosen group stays (it shows the other machines); with no group the first machine is chosen.
            self.selection.space = None;
            self.selection.pane = None;
            self.selection.machine = if self.selection.group.is_some() {
                None
            } else {
                self.world
                    .machines
                    .first()
                    .map(|m| machine_key(m).to_owned())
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

    /// Chooses a machine on its own: a chosen group is left (the pane of this very machine stays chosen). Choosing another
    /// machine forgets the chosen space and pane; choosing the same one changes nothing else.
    ///
    /// # Parameters
    /// - `key`: the machine to choose; an unknown key is ignored.
    ///
    /// TEST:model::tests[choosing_another_machine_forgets_space_and_pane, tapping_a_machine_leaves_the_group]
    pub fn select_machine(&mut self, key: &str) {
        if self.machine(key).is_none() {
            return;
        }
        self.selection.group = None;
        self.selection.group_machines.clear();
        if self.selection.machine.as_deref() == Some(key) {
            return;
        }
        self.selection.machine = Some(key.to_owned());
        self.selection.space = None;
        self.selection.pane = None;
    }

    /// Makes a machine the one that work happens on (a new space or terminal was just made there) without leaving the
    /// chosen group when the machine is one of its members; otherwise it is the same as [`Model::select_machine`].
    ///
    /// # Parameters
    /// - `key`: the machine; an unknown key is ignored.
    ///
    /// TEST:model::tests[working_on_a_member_machine_keeps_the_group]
    pub fn reach_machine(&mut self, key: &str) {
        if self.machine(key).is_none() {
            return;
        }
        let member = self.selection.group.is_some()
            && self.selection.group_machines.iter().any(|k| k == key);
        if !member {
            self.select_machine(key);
        } else if self.selection.machine.as_deref() != Some(key) {
            self.selection.machine = Some(key.to_owned());
            self.selection.space = None;
            self.selection.pane = None;
        }
    }

    /// The machines a space or a pane may be chosen in now: the machines of the chosen group, else the chosen machine.
    fn scope(&self) -> Vec<&MachineWorld> {
        if self.selection.group.is_some() {
            self.selection
                .group_machines
                .iter()
                .filter_map(|k| self.machine(k))
                .collect()
        } else {
            self.selected_machine().into_iter().collect()
        }
    }

    /// Chooses a group of machines.
    ///
    /// A group of one machine behaves as that machine (its pane stays chosen when it is that machine's). With several machines the
    /// list shows them all; the chosen pane stays chosen when its machine is one of them, otherwise nothing is chosen. A group
    /// that was not the chosen one and has nothing chosen below it takes `default`.
    ///
    /// # Parameters
    /// - `id`: the group's id.
    /// - `members`: the machines of the group now, in its order.
    /// - `default`: what the group opens with (the first space of its list and that space's first pane).
    ///
    /// TEST:model::tests[tapping_a_group_chooses_it_and_keeps_a_pane_of_its_machines, tapping_a_group_with_one_machine_chooses_that_machine, a_group_takes_the_default_pane_once]
    pub fn select_group(&mut self, id: &str, members: &[MachineKey], default: Option<Pick>) {
        let is_new = self.selection.group.as_deref() != Some(id);
        self.selection.group = Some(id.to_owned());
        self.selection.group_machines = members.to_vec();
        if let [only] = members {
            // One machine: the group is that machine, so it is the chosen machine at once.
            if self.selection.machine.as_deref() != Some(only.as_str()) {
                self.selection.space = None;
                self.selection.pane = None;
            }
            self.selection.machine = Some(only.clone());
        } else if self
            .selection
            .machine
            .as_deref()
            .is_some_and(|m| !members.iter().any(|k| k == m))
        {
            // The chosen pane lives on a machine that is not in this group.
            self.selection.machine = None;
            self.selection.space = None;
            self.selection.pane = None;
        }
        if is_new
            && self.selection.space.is_none()
            && let Some(pick) = default
        {
            self.selection.machine = Some(pick.machine);
            self.selection.space = Some(pick.space);
            self.selection.pane = pick.pane;
        }
    }

    /// The chosen group changed (a group was deleted, or its machines were edited): brings the choice back in line.
    ///
    /// A deleted group that was chosen is left (the pane of its machine, if one is chosen, stays as a pane of that machine). A
    /// chosen pane whose machine left the group is forgotten. A group that shrank to the machine of the pane keeps its choice.
    ///
    /// # Parameters
    /// - `id`: the group's id; nothing happens when it is not the chosen one.
    /// - `members`: the group's machines now, or `None` when the group is gone.
    ///
    /// TEST:model::tests[a_deleted_group_is_left_and_its_pane_stays, a_machine_that_left_the_group_takes_its_pane_away, a_group_that_shrank_to_the_machine_of_the_pane_keeps_it]
    pub fn group_changed(&mut self, id: &str, members: Option<&[MachineKey]>) {
        if self.selection.group.as_deref() != Some(id) {
            return;
        }
        let Some(members) = members else {
            self.selection.group = None;
            self.selection.group_machines.clear();
            if self.selection.machine.is_none() {
                // Nothing below the group was chosen: the window goes back to a machine, as it does at the start.
                self.selection.machine = self
                    .world
                    .machines
                    .first()
                    .map(|m| machine_key(m).to_owned());
            }
            return;
        };
        if self.selection.group_machines != members {
            self.selection.group_machines = members.to_vec();
        }
        if self
            .selection
            .machine
            .as_deref()
            .is_some_and(|m| !members.iter().any(|k| k == m))
        {
            self.selection.machine = None;
            self.selection.space = None;
            self.selection.pane = None;
        }
    }

    /// Chooses a space of a machine of the scope (see [`Model::select_space`]); space ids repeat between machines, so the
    /// machine is part of the choice. The chosen pane stays only if it is in that space of that machine.
    ///
    /// # Parameters
    /// - `machine`: the machine of the space.
    /// - `id`: the space to choose; one that is not in the machine, or a machine outside the scope, is ignored.
    ///
    /// TEST:model::tests[choosing_a_space_keeps_only_its_own_pane, a_space_of_a_group_is_chosen_with_its_machine]
    pub fn select_space_in(&mut self, machine: &str, id: &str) {
        let Some(space) = self
            .scope()
            .into_iter()
            .find(|m| machine_key(m) == machine)
            .and_then(|m| m.spaces.iter().find(|s| s.id == id))
        else {
            return;
        };
        let same_machine = self.selection.machine.as_deref() == Some(machine);
        let keep = self
            .selection
            .pane
            .as_deref()
            .filter(|p| same_machine && space.panes().any(|q| q.address == *p))
            .map(str::to_owned);
        self.selection.machine = Some(machine.to_owned());
        self.selection.space = Some(id.to_owned());
        self.selection.pane = keep;
    }

    /// Chooses a space of the chosen machine. The chosen pane stays only if it is in that space.
    ///
    /// # Parameters
    /// - `id`: the space to choose; one that is not in the chosen machine is ignored.
    ///
    /// TEST:model::tests[choosing_a_space_keeps_only_its_own_pane]
    pub fn select_space(&mut self, id: &str) {
        if let Some(machine) = self.selection.machine.clone() {
            self.select_space_in(&machine, id);
        }
    }

    /// Chooses a pane; its space and machine are chosen with it. Pane addresses are unique across machines. The pane has to be
    /// on a machine of the scope: the chosen machine, or any machine of the chosen group.
    ///
    /// # Parameters
    /// - `address`: the pane to choose; one that is not in the scope is ignored.
    ///
    /// TEST:model::tests[choosing_a_pane_chooses_its_space, choosing_a_pane_of_a_group_sets_its_machine]
    pub fn select_pane(&mut self, address: &str) {
        let Some((machine, space)) = self.scope().into_iter().find_map(|m| {
            m.spaces
                .iter()
                .find(|s| s.panes().any(|p| p.address == address))
                .map(|s| (machine_key(m).to_owned(), s.id.clone()))
        }) else {
            return;
        };
        self.selection.machine = Some(machine);
        self.selection.space = Some(space);
        self.selection.pane = Some(address.to_owned());
    }

    /// Chooses the first pane when no pane is chosen (the window shows a terminal at once): the first pane of the
    /// chosen space when a space is chosen and still there, else the first pane of the chosen machine. (A closed pane
    /// has its own rule, see `workspaces::after_close`.)
    ///
    /// # Returns
    /// Whether a pane was chosen now.
    ///
    /// TEST:model::tests[the_first_pane_is_chosen_only_when_none_is, the_first_pane_comes_from_the_chosen_space]
    pub fn select_first_pane(&mut self) -> bool {
        if self.selection.pane.is_some() {
            return false;
        }
        let first = self
            .selected_machine()
            .and_then(|m| {
                // The chosen space first: `apply` keeps it when only its pane went away.
                self.selected_space()
                    .and_then(|s| s.panes().next())
                    .or_else(|| m.spaces.iter().flat_map(Space::panes).next())
            })
            .map(|p| p.address.clone());
        match first {
            Some(address) => {
                self.select_pane(&address);
                true
            }
            None => false,
        }
    }

    /// Brings a remembered choice back, when what it names is there.
    ///
    /// The pane must be in the remembered space of the remembered machine: a terminal number can be handed to another
    /// terminal after the core restarted, and then the choice is not restored (it is [`Restored::Gone`]). A remembered
    /// group is restored only when it still exists (`members` is its machines now) and holds the machine; otherwise the
    /// choice comes back as a plain machine and pane.
    ///
    /// # Parameters
    /// - `wanted`: the remembered choice.
    /// - `members`: the machines of the remembered group now, or `None` when the group is gone (or none was chosen).
    ///
    /// # Returns
    /// How it ended; the selection changes only on [`Restored::Done`].
    // TEST:model::tests[a_remembered_pane_is_restored, a_remembered_pane_waits_for_its_machine, a_remembered_pane_that_is_gone_is_given_up, a_remembered_group_comes_back_only_when_it_exists]
    pub fn restore(&mut self, wanted: &Remembered, members: Option<&[MachineKey]>) -> Restored {
        let Some(key) = wanted.machine.as_deref() else {
            // A group with nothing chosen below it: only the group is brought back.
            return match (wanted.group.as_deref(), members) {
                (Some(id), Some(members)) => {
                    self.selection.group = Some(id.to_owned());
                    self.selection.group_machines = members.to_vec();
                    self.selection.machine = None;
                    self.selection.space = None;
                    self.selection.pane = None;
                    Restored::Done
                }
                _ => Restored::Gone,
            };
        };
        let Some(machine) = self.machine(key) else {
            return Restored::Waiting;
        };
        if !machine.connected() || machine.pane_count() == 0 {
            // Its panes are not listed (yet): the line may still be coming up.
            return Restored::Waiting;
        }
        // The space (and the pane in it) that the choice names.
        let space = match (wanted.space.as_deref(), wanted.pane.as_deref()) {
            (Some(space), Some(pane)) => machine
                .spaces
                .iter()
                .find(|s| s.id == space && s.panes().any(|p| p.address == pane))
                .map(|s| s.id.clone()),
            (Some(space), None) => machine
                .spaces
                .iter()
                .find(|s| s.id == space)
                .map(|s| s.id.clone()),
            (None, _) => None,
        };
        if wanted.space.is_some() && space.is_none() {
            return Restored::Gone;
        }
        // The group stays only when it still exists and holds the machine.
        let group = wanted
            .group
            .as_deref()
            .zip(members)
            .filter(|(_, m)| m.iter().any(|k| k == key));
        match group {
            Some((id, members)) => {
                self.selection.group = Some(id.to_owned());
                self.selection.group_machines = members.to_vec();
            }
            None => {
                self.selection.group = None;
                self.selection.group_machines.clear();
            }
        }
        self.selection.machine = Some(key.to_owned());
        self.selection.space = space;
        self.selection.pane = wanted
            .space
            .is_some()
            .then(|| wanted.pane.clone())
            .flatten();
        Restored::Done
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
            cols: 0,
            rows: 0,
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
            ..World::default()
        }
    }

    #[test]
    fn a_choice_is_remembered_and_matches_itself() {
        let mut model = Model::new(world());
        model.select_pane("t3");
        let kept = model.selection.remembered();
        assert_eq!(kept.machine.as_deref(), Some(""));
        assert_eq!(kept.space.as_deref(), Some("sp2"));
        assert_eq!(kept.pane.as_deref(), Some("t3"));
        assert!(kept.matches(&model.selection));
        model.select_pane("t1");
        assert!(!kept.matches(&model.selection));
    }

    #[test]
    fn a_remembered_pane_is_restored() {
        let mut model = Model::new(world());
        let wanted = Remembered {
            machine: Some("box".into()),
            space: Some("spb".into()),
            pane: Some("box/t1".into()),
            ..Remembered::default()
        };
        assert_eq!(model.restore(&wanted, None), Restored::Done);
        assert_eq!(model.selection.machine.as_deref(), Some("box"));
        assert_eq!(model.selection.space.as_deref(), Some("spb"));
        assert_eq!(model.selection.pane.as_deref(), Some("box/t1"));
        assert!(model.selection.group.is_none());
    }

    #[test]
    fn a_remembered_pane_waits_for_its_machine() {
        // The machine is not in the world yet.
        let mut model = Model::new(world());
        model.select_pane("t2");
        let wanted = Remembered {
            machine: Some("later".into()),
            space: Some("x".into()),
            pane: Some("later/t1".into()),
            ..Remembered::default()
        };
        assert_eq!(model.restore(&wanted, None), Restored::Waiting);
        // The machine is there but its line is down, or no pane is listed yet.
        let mut down = world();
        down.machines[1].info.as_mut().unwrap().connection = Connection::Connecting;
        let mut model = Model::new(down);
        model.select_pane("t2");
        let wanted = Remembered {
            machine: Some("box".into()),
            space: Some("spb".into()),
            pane: Some("box/t1".into()),
            ..Remembered::default()
        };
        assert_eq!(model.restore(&wanted, None), Restored::Waiting);
        let mut empty = world();
        empty.machines[1].spaces.clear();
        let mut model = Model::new(empty);
        model.select_pane("t2");
        assert_eq!(model.restore(&wanted, None), Restored::Waiting);
        // Nothing changed while it waited.
        assert_eq!(model.selection.pane.as_deref(), Some("t2"));
    }

    #[test]
    fn a_remembered_pane_that_is_gone_is_given_up() {
        let mut model = Model::new(world());
        model.select_pane("t2");
        // The pane is not there any more.
        let gone = Remembered {
            machine: Some("".into()),
            space: Some("sp1".into()),
            pane: Some("t9".into()),
            ..Remembered::default()
        };
        assert_eq!(model.restore(&gone, None), Restored::Gone);
        // The terminal number now belongs to a pane of another space: it is not the pane that was chosen.
        let reused = Remembered {
            machine: Some("".into()),
            space: Some("sp1".into()),
            pane: Some("t3".into()),
            ..Remembered::default()
        };
        assert_eq!(model.restore(&reused, None), Restored::Gone);
        assert_eq!(model.selection.pane.as_deref(), Some("t2"));
    }

    #[test]
    fn a_remembered_group_comes_back_only_when_it_exists() {
        let members = vec![String::new(), "box".to_owned()];
        let wanted = Remembered {
            group: Some("g1".into()),
            machine: Some("box".into()),
            space: Some("spb".into()),
            pane: Some("box/t1".into()),
        };
        let mut model = Model::new(world());
        assert_eq!(model.restore(&wanted, Some(&members)), Restored::Done);
        assert_eq!(model.selection.group.as_deref(), Some("g1"));
        assert_eq!(model.selection.group_machines, members);
        assert_eq!(model.selection.pane.as_deref(), Some("box/t1"));
        // The group was deleted: the pane comes back as a plain pane of its machine.
        let mut model = Model::new(world());
        assert_eq!(model.restore(&wanted, None), Restored::Done);
        assert!(model.selection.group.is_none() && model.selection.group_machines.is_empty());
        assert_eq!(model.selection.pane.as_deref(), Some("box/t1"));
        // The machine left the group: the same.
        let mut model = Model::new(world());
        assert_eq!(
            model.restore(&wanted, Some(&[String::new()])),
            Restored::Done
        );
        assert!(model.selection.group.is_none());
        // A group with nothing chosen below it comes back as it was, and is gone with the group.
        let only_group = Remembered {
            group: Some("g1".into()),
            ..Remembered::default()
        };
        let mut model = Model::new(world());
        assert_eq!(model.restore(&only_group, Some(&members)), Restored::Done);
        assert!(model.selection.machine.is_none() && model.selection.group.is_some());
        assert_eq!(model.restore(&only_group, None), Restored::Gone);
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
            ..World::default()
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
            ..World::default()
        });
        assert!(!empty.select_first_pane());
    }

    /// A pane that was closed leaves its workspace chosen, so the next pane comes from that workspace and not from the
    /// first workspace of the machine.
    // TEST:model::tests[the_first_pane_comes_from_the_chosen_space]
    #[test]
    fn the_first_pane_comes_from_the_chosen_space() {
        // `sp2` holds two tab groups, `t3` and `t4`; `sp1` (listed first) holds `t1` and `t2`.
        let two_tabs = || {
            let mut w = world();
            let sp2 = &mut w.machines[0].spaces[1];
            let mut second = sp2.tabs[0].clone();
            second.id = "sp2-tab2".to_owned();
            second.panes = vec![pane("t4", AgentStatus::Idle)];
            sp2.tabs.push(second);
            w
        };
        let mut model = Model::new(two_tabs());
        model.select_pane("t4");
        // The second tab group goes away with its only pane: the first pane of `sp2` is chosen, not `t1` of `sp1`.
        let mut next = two_tabs();
        next.machines[0].spaces[1].tabs.pop();
        model.apply(next);
        assert_eq!(model.selection.space.as_deref(), Some("sp2"));
        assert!(model.selection.pane.is_none());
        assert!(model.select_first_pane());
        assert_eq!(model.selection.pane.as_deref(), Some("t3"));
        assert_eq!(model.selection.space.as_deref(), Some("sp2"));
        // With no space chosen the machine's first pane is still the answer.
        let mut model = Model::new(two_tabs());
        assert!(model.select_first_pane());
        assert_eq!(model.selection.pane.as_deref(), Some("t1"));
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

    /// Both machines have a space `sp1` holding a pane, so the same ids live on two machines.
    fn twin_world() -> World {
        World {
            machines: vec![
                machine(
                    None,
                    vec![space("sp1", vec![pane("t1", AgentStatus::Working)])],
                ),
                machine(
                    Some("box"),
                    vec![space("sp1", vec![pane("box/t1", AgentStatus::Done)])],
                ),
            ],
            ..World::default()
        }
    }

    /// The machine keys as the group functions take them.
    fn keys(list: &[&str]) -> Vec<MachineKey> {
        list.iter().map(|k| (*k).to_owned()).collect()
    }

    #[test]
    fn tapping_a_group_chooses_it_and_keeps_a_pane_of_its_machines() {
        let mut model = Model::new(world());
        model.select_pane("t2");
        model.select_group("g", &keys(&["", "box"]), None);
        assert_eq!(model.selection.group.as_deref(), Some("g"));
        // The pane lives on a machine of the group, so it stays chosen.
        assert_eq!(model.selection.machine.as_deref(), Some(""));
        assert_eq!(model.selection.pane.as_deref(), Some("t2"));
        // A group that does not hold the pane's machine leaves nothing chosen.
        model.select_group("h", &keys(&["box", "far"]), None);
        assert_eq!(model.selection.group.as_deref(), Some("h"));
        assert!(model.selection.machine.is_none());
        assert!(model.selection.space.is_none() && model.selection.pane.is_none());
        // Nothing chosen below a group is not a missing machine: the next world keeps the group and does not pick a machine.
        model.apply(world());
        assert_eq!(model.selection.group.as_deref(), Some("h"));
        assert!(model.selection.machine.is_none());
    }

    #[test]
    fn tapping_a_group_with_one_machine_chooses_that_machine() {
        let mut model = Model::new(world());
        model.select_pane("t2");
        model.select_group("g", &keys(&["box"]), None);
        assert_eq!(model.selection.machine.as_deref(), Some("box"));
        assert!(model.selection.space.is_none() && model.selection.pane.is_none());
        // The pane of that machine does stay.
        model.select_pane("box/t1");
        model.select_group("g", &keys(&["box"]), None);
        assert_eq!(model.selection.pane.as_deref(), Some("box/t1"));
    }

    #[test]
    fn a_group_takes_the_default_pane_once() {
        let pick = || {
            Some(Pick {
                machine: "box".to_owned(),
                space: "spb".to_owned(),
                pane: Some("box/t1".to_owned()),
            })
        };
        // A new group with no space chosen takes what it opens with.
        let mut model = Model::new(world());
        model.select_group("g", &keys(&["", "box"]), pick());
        assert_eq!(model.selection.machine.as_deref(), Some("box"));
        assert_eq!(model.selection.pane.as_deref(), Some("box/t1"));
        // The same group again does not change what is chosen.
        model.select_pane("t3");
        model.select_group(
            "g",
            &keys(&["", "box"]),
            Some(Pick {
                machine: "box".to_owned(),
                space: "spb".to_owned(),
                pane: Some("box/t1".to_owned()),
            }),
        );
        assert_eq!(model.selection.machine.as_deref(), Some(""));
        assert_eq!(model.selection.pane.as_deref(), Some("t3"));
        // A group with something chosen below it does not take it either.
        let mut chosen = Model::new(world());
        chosen.select_pane("t3");
        chosen.select_group("h", &keys(&["", "box"]), pick());
        assert_eq!(chosen.selection.pane.as_deref(), Some("t3"));
    }

    #[test]
    fn tapping_a_machine_leaves_the_group() {
        let mut model = Model::new(world());
        model.select_group("g", &keys(&["", "box"]), None);
        model.select_machine("box");
        assert!(model.selection.group.is_none() && model.selection.group_machines.is_empty());
        assert_eq!(model.selection.machine.as_deref(), Some("box"));
        // The pane of the very same machine stays chosen when the group is left.
        model.select_pane("box/t1");
        model.select_group("g", &keys(&["", "box"]), None);
        model.select_machine("box");
        assert_eq!(model.selection.pane.as_deref(), Some("box/t1"));
    }

    #[test]
    fn working_on_a_member_machine_keeps_the_group() {
        let mut model = Model::new(world());
        model.select_group("g", &keys(&["", "box"]), None);
        model.reach_machine("box");
        assert_eq!(model.selection.group.as_deref(), Some("g"));
        assert_eq!(model.selection.machine.as_deref(), Some("box"));
        // A machine outside the group is chosen on its own, like a tap on its card.
        model.select_group("h", &keys(&[""]), None);
        model.reach_machine("box");
        assert!(model.selection.group.is_none());
        assert_eq!(model.selection.machine.as_deref(), Some("box"));
    }

    #[test]
    fn choosing_a_pane_of_a_group_sets_its_machine() {
        let mut model = Model::new(world());
        model.select_group("g", &keys(&["", "box"]), None);
        model.select_pane("box/t1");
        assert_eq!(model.selection.machine.as_deref(), Some("box"));
        assert_eq!(model.selection.space.as_deref(), Some("spb"));
        model.select_pane("t3");
        assert_eq!(model.selection.machine.as_deref(), Some(""));
        // A pane of a machine that is not in the group is ignored.
        model.select_group("h", &keys(&[""]), None);
        model.select_pane("box/t1");
        assert_eq!(model.selection.pane.as_deref(), Some("t3"));
    }

    #[test]
    fn a_space_of_a_group_is_chosen_with_its_machine() {
        let mut model = Model::new(twin_world());
        model.select_group("g", &keys(&["", "box"]), None);
        model.select_pane("t1");
        // The same space id on the other machine is another space: the pane of the first one does not stay.
        model.select_space_in("box", "sp1");
        assert_eq!(model.selection.machine.as_deref(), Some("box"));
        assert_eq!(model.selection.space.as_deref(), Some("sp1"));
        assert!(model.selection.pane.is_none());
        // A machine outside the scope is ignored.
        model.select_group("h", &keys(&[""]), None);
        model.select_space_in("box", "sp1");
        assert_eq!(model.selection.machine.as_deref(), Some(""));
        model.select_space_in("far", "sp1");
        assert_eq!(model.selection.machine.as_deref(), Some(""));
    }

    #[test]
    fn a_deleted_group_is_left_and_its_pane_stays() {
        let mut model = Model::new(world());
        model.select_pane("t2");
        model.select_group("g", &keys(&["", "box"]), None);
        model.group_changed("g", None);
        assert!(model.selection.group.is_none() && model.selection.group_machines.is_empty());
        // The pane stays, now as a pane of its machine.
        assert_eq!(model.selection.machine.as_deref(), Some(""));
        assert_eq!(model.selection.pane.as_deref(), Some("t2"));
        // With nothing chosen below the group the window goes back to the first machine.
        model.select_group("h", &keys(&["box", "far"]), None);
        assert!(model.selection.machine.is_none());
        model.group_changed("h", None);
        assert!(model.selection.group.is_none());
        assert_eq!(model.selection.machine.as_deref(), Some(""));
    }

    #[test]
    fn a_machine_that_left_the_group_takes_its_pane_away() {
        let mut model = Model::new(world());
        model.select_pane("t2");
        model.select_group("g", &keys(&["", "box"]), None);
        model.group_changed("g", Some(&keys(&["box", "far"])));
        assert_eq!(model.selection.group.as_deref(), Some("g"));
        assert!(model.selection.machine.is_none());
        assert!(model.selection.space.is_none() && model.selection.pane.is_none());
        assert_eq!(model.selection.group_machines, keys(&["box", "far"]));
    }

    #[test]
    fn a_group_that_shrank_to_the_machine_of_the_pane_keeps_it() {
        let mut model = Model::new(world());
        model.select_pane("t2");
        model.select_group("g", &keys(&["", "box"]), None);
        model.group_changed("g", Some(&keys(&[""])));
        assert_eq!(model.selection.group.as_deref(), Some("g"));
        assert_eq!(model.selection.pane.as_deref(), Some("t2"));
    }

    #[test]
    fn another_group_changing_does_nothing() {
        let mut model = Model::new(world());
        model.select_pane("t2");
        model.select_group("g", &keys(&["", "box"]), None);
        model.group_changed("other", None);
        assert_eq!(model.selection.group.as_deref(), Some("g"));
        assert_eq!(model.selection.pane.as_deref(), Some("t2"));
    }

    #[test]
    fn a_lost_machine_keeps_the_group() {
        let mut model = Model::new(world());
        model.select_group("g", &keys(&["", "box"]), None);
        model.select_pane("box/t1");
        model.apply(World {
            machines: vec![machine(None, vec![])],
            ..World::default()
        });
        assert_eq!(model.selection.group.as_deref(), Some("g"));
        assert!(model.selection.machine.is_none() && model.selection.pane.is_none());
    }
}
