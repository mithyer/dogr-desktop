//! What the main window shows: machines, their spaces, their panes, and which of them is selected.
//!
//! No GPUI and no network here. The structure and the selection rules follow the iPad app (`herdogr-app.md`): a machine
//! has spaces (workspaces) and a space has panes (the agents and shells). Choosing another machine forgets the chosen
//! space and pane; choosing a pane also chooses its space. Real spaces will come from herdr-core (a later step); today the
//! model is filled with a few made-up machines and one real local pane (see `sample()`).

/// A machine's number in the model.
pub type MachineId = u32;
/// A space's number in the model.
pub type SpaceId = u32;
/// A pane's number in the model.
pub type PaneId = u32;

/// How far a machine can be reached; each value has a text key (`machines.state.*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Connection {
    /// Reachable and working.
    Online,
    /// Being connected.
    Connecting,
    /// Not reachable.
    Offline,
}

/// What a pane's program is doing; each value has a colour token of the theme (`working`, `blocked`, `done`, `idle`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneStatus {
    /// The agent is working.
    Working,
    /// The agent waits for the person.
    Blocked,
    /// The agent has finished.
    Done,
    /// Nothing is happening.
    Idle,
}

/// One terminal in a space.
#[derive(Debug, Clone, PartialEq)]
pub struct Pane {
    /// The pane's number.
    pub id: PaneId,
    /// The program's name as the machine reports it (data, not a translated text).
    pub title: String,
    /// What the program is doing.
    pub status: PaneStatus,
    /// Whether a real terminal is behind the pane (false for a made-up one).
    pub live: bool,
}

/// A workspace: a folder's worth of panes.
#[derive(Debug, Clone, PartialEq)]
pub struct Space {
    /// The space's number.
    pub id: SpaceId,
    /// The space's name (data).
    pub name: String,
    /// The panes in it.
    pub panes: Vec<Pane>,
}

/// A computer the app can show spaces of.
#[derive(Debug, Clone, PartialEq)]
pub struct Machine {
    /// The machine's number.
    pub id: MachineId,
    /// The name the person gave it (data).
    pub name: String,
    /// Whether it can be reached.
    pub connection: Connection,
    /// Its spaces.
    pub spaces: Vec<Space>,
    /// Whether the machine is made up (shown with the demo line, AGENTS.md "demo" idea of the iOS app).
    pub sample: bool,
}

impl Machine {
    /// How many panes the machine has in all its spaces.
    pub fn pane_count(&self) -> usize {
        self.spaces.iter().map(|s| s.panes.len()).sum()
    }

    /// How many panes wait for the person ("N need you").
    pub fn attention_count(&self) -> usize {
        self.spaces
            .iter()
            .flat_map(|s| &s.panes)
            .filter(|p| p.status == PaneStatus::Blocked)
            .count()
    }
}

/// What is chosen in each column.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Selection {
    /// The chosen machine.
    pub machine: Option<MachineId>,
    /// The chosen space of that machine.
    pub space: Option<SpaceId>,
    /// The chosen pane of that space.
    pub pane: Option<PaneId>,
}

/// All machines and the selection.
#[derive(Debug, Clone, PartialEq)]
pub struct Model {
    /// The machines, in list order.
    pub machines: Vec<Machine>,
    /// What is chosen.
    pub selection: Selection,
}

impl Model {
    /// The chosen machine.
    pub fn selected_machine(&self) -> Option<&Machine> {
        let id = self.selection.machine?;
        self.machines.iter().find(|m| m.id == id)
    }

    /// The chosen space.
    pub fn selected_space(&self) -> Option<&Space> {
        let id = self.selection.space?;
        self.selected_machine()?.spaces.iter().find(|s| s.id == id)
    }

    /// The chosen pane.
    pub fn selected_pane(&self) -> Option<&Pane> {
        let id = self.selection.pane?;
        self.selected_space()?.panes.iter().find(|p| p.id == id)
    }

    /// Chooses a machine. Choosing another one forgets the chosen space and pane; choosing the same one changes nothing.
    ///
    /// # Parameters
    /// - `id`: the machine to choose; an unknown id is ignored.
    ///
    /// TEST:model::tests[choosing_another_machine_forgets_space_and_pane]
    pub fn select_machine(&mut self, id: MachineId) {
        if self.selection.machine == Some(id) || !self.machines.iter().any(|m| m.id == id) {
            return;
        }
        self.selection = Selection {
            machine: Some(id),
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
    pub fn select_space(&mut self, id: SpaceId) {
        let Some(machine) = self.selected_machine() else {
            return;
        };
        let Some(space) = machine.spaces.iter().find(|s| s.id == id) else {
            return;
        };
        let keep = self
            .selection
            .pane
            .filter(|p| space.panes.iter().any(|q| q.id == *p));
        self.selection.space = Some(id);
        self.selection.pane = keep;
    }

    /// Chooses a pane of the chosen machine; its space is chosen with it.
    ///
    /// # Parameters
    /// - `id`: the pane to choose; one that is not in the chosen machine is ignored.
    ///
    /// TEST:model::tests[choosing_a_pane_chooses_its_space]
    pub fn select_pane(&mut self, id: PaneId) {
        let Some(machine) = self.selected_machine() else {
            return;
        };
        let Some(space) = machine
            .spaces
            .iter()
            .find(|s| s.panes.iter().any(|p| p.id == id))
        else {
            return;
        };
        self.selection.space = Some(space.id);
        self.selection.pane = Some(id);
    }

    /// The id of the pane that has a real terminal behind it, if the model has one.
    pub fn live_pane(&self) -> Option<PaneId> {
        self.machines
            .iter()
            .flat_map(|m| &m.spaces)
            .flat_map(|s| &s.panes)
            .find(|p| p.live)
            .map(|p| p.id)
    }
}

/// The model the skeleton starts with: the real local machine with one live shell, and two made-up machines so the
/// columns have something to choose from. Every name here is invented; no computer of anyone is meant.
///
/// The local shell is chosen at the start so the window shows a terminal at once.
/// TEST:model::tests[sample_has_one_live_pane_selected]
pub fn sample() -> Model {
    let pane = |id, title: &str, status, live| Pane {
        id,
        title: title.to_owned(),
        status,
        live,
    };
    let space = |id, name: &str, panes| Space {
        id,
        name: name.to_owned(),
        panes,
    };
    let machines = vec![
        Machine {
            id: 1,
            name: "This Mac".to_owned(),
            connection: Connection::Online,
            spaces: vec![space(
                10,
                "scratch",
                vec![pane(100, "zsh", PaneStatus::Idle, true)],
            )],
            sample: false,
        },
        Machine {
            id: 2,
            name: "studio-mac".to_owned(),
            connection: Connection::Online,
            spaces: vec![
                space(
                    20,
                    "herdogr",
                    vec![
                        pane(200, "pi", PaneStatus::Working, false),
                        pane(201, "claude", PaneStatus::Blocked, false),
                    ],
                ),
                space(21, "docs", vec![pane(210, "zsh", PaneStatus::Idle, false)]),
            ],
            sample: true,
        },
        Machine {
            id: 3,
            name: "linux-box".to_owned(),
            connection: Connection::Offline,
            spaces: vec![],
            sample: true,
        },
    ];
    Model {
        machines,
        selection: Selection {
            machine: Some(1),
            space: Some(10),
            pane: Some(100),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_has_one_live_pane_selected() {
        let model = sample();
        assert_eq!(model.live_pane(), Some(100));
        assert_eq!(model.selected_pane().map(|p| p.live), Some(true));
        assert_eq!(model.machines.iter().filter(|m| !m.sample).count(), 1);
    }

    #[test]
    fn choosing_another_machine_forgets_space_and_pane() {
        let mut model = sample();
        model.select_machine(2);
        assert_eq!(model.selection.machine, Some(2));
        assert_eq!((model.selection.space, model.selection.pane), (None, None));
        // The same machine again keeps what was chosen in it.
        model.select_pane(201);
        model.select_machine(2);
        assert_eq!(model.selection.pane, Some(201));
        // An unknown machine changes nothing.
        model.select_machine(99);
        assert_eq!(model.selection.machine, Some(2));
    }

    #[test]
    fn choosing_a_pane_chooses_its_space() {
        let mut model = sample();
        model.select_machine(2);
        model.select_pane(210);
        assert_eq!(model.selection.space, Some(21));
        assert_eq!(model.selected_pane().map(|p| p.title.as_str()), Some("zsh"));
        // A pane of another machine is ignored.
        model.select_pane(100);
        assert_eq!(model.selection.pane, Some(210));
    }

    #[test]
    fn choosing_a_space_keeps_only_its_own_pane() {
        let mut model = sample();
        model.select_machine(2);
        model.select_pane(200);
        model.select_space(20);
        assert_eq!(model.selection.pane, Some(200));
        model.select_space(21);
        assert_eq!(model.selection.pane, None);
        // A space of another machine is ignored.
        model.select_space(10);
        assert_eq!(model.selection.space, Some(21));
    }

    #[test]
    fn counts_follow_the_panes() {
        let model = sample();
        let studio = &model.machines[1];
        assert_eq!((studio.spaces.len(), studio.pane_count()), (2, 3));
        assert_eq!(studio.attention_count(), 1);
        assert_eq!(model.machines[2].pane_count(), 0);
    }
}
