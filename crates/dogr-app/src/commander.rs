//! Which space has a commander: a pi started with `dgrm` (dogr-pi-commander) that directs the other agents of its space.
//!
//! The start command writes what it claims into one document per machine (`dogr_hc::feed::COMMANDER_DOCUMENT`), and this
//! module reads it out of the watch's snapshot. The window never writes the document: `dgrm` alone decides who gets a space,
//! also when two are started at the same moment. A claim can stay behind when the commander was killed and something else
//! can be started in the same terminal, so a claim counts here only while `dgrm` is in front there, or, where the core does
//! not say what is in front, while a pi runs there.
// TEST:commander::tests (this file)
use crate::agent_dots::Level;
use crate::identity::{machine_key, pane_key};
use crate::seen_share::local_address;
use crate::unseen::Unseen;
use crate::workspaces::folder_tail;
use crate::world_view::{MachineView, PaneView};
use dogr_hc::agents::{self, Agent, COMMANDER};
use dogr_hc::facts::{AgentStatus, SHELL_AGENT};
use dogr_hc::feed::COMMANDER_DOCUMENT;
use dogr_shell::herdr::DocumentSnapshot;
use dogr_shell::{Machine, Pane};
use serde::Deserialize;
use std::collections::HashMap;

/// The form of the document this Dogr can read (`SCHEMA` in `src/claim.ts` of dogr-pi-commander).
const SCHEMA: &str = "dogr-pi-commander.claims/1";

/// The label on every terminal a commander starts; its value is the id of the commander's space (`DIRECTED_LABEL` in
/// `src/world.ts` of dogr-pi-commander).
const DIRECTED_LABEL: &str = "dogr.commander";

/// The name the setup script runs under: a terminal whose command line holds it has a commander on its way, or running (the
/// script becomes `dgrm`, and the shell around it keeps its command line).
const SETUP_NAME: &str = "dogr-commander-setup";

/// The oldest `dgrm` this Dogr accepts. An older one on this computer is updated before a commander starts; for a newer
/// one the window looks at the version tags of dogr-pi-commander ([`crate::dgrm_tool`]), so this number does not follow every
/// version. 0.9.9 is the owner's choice of 2026-12-26. What Dogr cannot do without came with 0.5.0 (it tells its state).
// TEST:tools/check-dgrm-pin.py (the version has to be published)
pub const DGRM_OLDEST: &str = "0.9.9";

/// Says what a commander needs and this computer lacks, installs it after a yes, and becomes `dgrm`. The same script looks for
/// `dgrm` and installs it for the settings ([`setup_argv`]).
const SETUP: &str = include_str!("../../../resources/commander-setup.sh");

/// What a space offers for its commander.
#[derive(Debug, PartialEq, Eq)]
pub enum Offer {
    /// It runs: go to its pane (the key).
    Open(String),
    /// Everything is there: start it.
    Start,
    /// Something is missing on this computer: these programs are installed first, in a terminal.
    Install(Vec<&'static str>),
    /// Something is missing on another machine, where Dogr installs nothing.
    Unsupported,
    /// Nothing: the space is a commander's worktree, or the machine has not said yet what it has.
    Nothing,
}

/// The document as it is written.
#[derive(Deserialize)]
struct Wire {
    /// Names the form.
    schema: String,
    /// The claim of each space, by the space's id.
    spaces: HashMap<String, Claim>,
}

/// The claim of one space. The other fields of the document are for the start command only.
#[derive(Deserialize)]
struct Claim {
    /// The address of the terminal the commander runs in.
    terminal: String,
}

/// The claims of all machines.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Commanders {
    /// The terminal of the commander, as its own machine calls it ([`local_address`]), by the key of the machine and the id
    /// of the space.
    terminals: HashMap<(String, String), String>,
}

impl Commanders {
    /// One claim, for the tests of other modules.
    ///
    /// # Parameters
    /// - `machine`: the machine.
    /// - `space`: the claimed space's id.
    /// - `terminal`: the commander's terminal, as its machine calls it.
    #[cfg(test)]
    pub fn claiming(machine: &Machine, space: &str, terminal: &str) -> Self {
        let claim = ((machine.key(), space.to_owned()), terminal.to_owned());
        Self {
            terminals: HashMap::from([claim]),
        }
    }

    /// Takes the claims out of the watch's snapshot.
    ///
    /// A document that could not be read this time says nothing about its machine, so the claims it had stay: a slow
    /// connection misses a reading now and then, and the commander would turn into a plain row for some seconds and its agents
    /// would send their own messages. An old claim does no harm, because it counts only while `dgrm` runs in its terminal
    /// ([`Commanders::pane_of`]).
    ///
    /// # Parameters
    /// - `documents`: the documents of the last watch step. A machine whose document has a form this Dogr does not know has
    ///   no claims: the mark is missing then, and `dgrm` still refuses a second commander by itself.
    // TEST:commander::tests[a_claim_names_the_pane_of_its_space, a_document_of_another_form_is_not_read, a_claim_stays_while_its_document_cannot_be_read]
    pub fn receive(&mut self, documents: &DocumentSnapshot) {
        for entry in &documents.entries {
            if entry.name != COMMANDER_DOCUMENT {
                continue;
            }
            let Some(document) = &entry.document else {
                continue;
            };
            let machine = machine_key(&entry.machine);
            self.terminals.retain(|(claimed, _), _| *claimed != machine);
            let Ok(wire) = serde_json::from_value::<Wire>(document.value.clone()) else {
                continue;
            };
            if wire.schema != SCHEMA {
                continue;
            }
            for (space, claim) in wire.spaces {
                let terminal = local_address(&claim.terminal).to_owned();
                self.terminals.insert((machine.clone(), space), terminal);
            }
        }
    }

    /// Whether a pane is the commander of the space it is in. A claim of another space does not mark it.
    ///
    /// # Parameters
    /// - `machine`: the machine as the world shows it now.
    /// - `pane`: the pane's key.
    // TEST:commander::tests[a_claim_names_the_pane_of_its_space, a_claim_does_not_mark_a_pane_of_another_space]
    pub fn marks(&self, machine: &Machine, pane: &str) -> bool {
        let key = machine.key();
        self.terminals
            .keys()
            .filter(|(claimed, _)| *claimed == key)
            .any(|(_, space)| self.pane_of(machine, space).as_deref() == Some(pane))
    }

    /// The commander of a space.
    ///
    /// # Parameters
    /// - `machine`: the machine as the world shows it now.
    /// - `space`: the space's id.
    ///
    /// # Returns
    /// The key of its pane; `None` when nobody claimed the space or when the claim was left behind (the terminal is gone, is in
    /// another space, or runs something else now).
    // TEST:commander::tests[a_claim_names_the_pane_of_its_space, a_claim_that_was_left_behind_does_not_count, a_terminal_of_another_machine_has_its_name_in_front, another_program_in_the_commanders_terminal_is_no_commander, a_dgrm_the_core_sees_no_agent_in_is_the_commander]
    pub fn pane_of(&self, machine: &Machine, space: &str) -> Option<String> {
        let terminal = self.terminals.get(&(machine.key(), space.to_owned()))?;
        machine
            .workspace(space)?
            .tabs
            .iter()
            .flat_map(|tab| &tab.panes)
            // The world puts the name of another machine in front of its addresses (`box/t2`), the claim holds the machine's
            // own (`t2`), so both are compared without it.
            .find(|pane| local_address(&pane.id.0.native) == terminal && runs_commander(pane))
            .map(|pane| pane_key(&pane.id))
    }

    /// The space whose commander speaks for a pane: it directs the agent there, runs, and says what it does, so that a
    /// message about the commander tells of its agents, too. A `dgrm` older than 0.5.0 says nothing, and then nobody would
    /// speak if its agents were quiet.
    ///
    /// # Parameters
    /// - `machine`: the machine as the world shows it now.
    /// - `pane`: a pane of that machine.
    ///
    /// # Returns
    /// The id of the commander's space, which is another one than the pane's for an agent in a worktree.
    // TEST:commander::tests[a_commander_speaks_for_its_agents_while_it_says_what_it_does]
    pub fn speaks_for<'a>(&self, machine: &Machine, pane: &'a Pane) -> Option<&'a str> {
        let home = home_of(pane)?;
        let commander = self.pane_of(machine, home)?;
        machine
            .panes()
            .find(|pane| pane_key(&pane.id) == commander)
            .is_some_and(|pane| pane.facts().status != AgentStatus::Unknown)
            .then_some(home)
    }

    /// The agents whose finished turn the person sees by looking at their commander: where only the commander tells of its
    /// agents, reading it is reading about them, so their dots need no look of their own.
    ///
    /// Only a finished agent is among them. One that works has nothing to look at yet, and a question in an agent's own
    /// terminal is answered there, not at the commander.
    ///
    /// # Parameters
    /// - `machines`: every machine of the world.
    /// - `shown`: the keys of the panes on the screen.
    /// - `tells_alone`: whether only the commander of a space (given by its machine and id) sends messages, not its agents.
    ///
    /// # Returns
    /// The keys of their panes, those in the commander's worktrees too.
    // TEST:commander::tests[a_look_at_the_commander_is_a_look_at_its_finished_agents]
    pub fn seen_through(
        &self,
        machines: &[Machine],
        shown: &[String],
        tells_alone: impl Fn(&Machine, &str) -> bool,
    ) -> Vec<String> {
        let mut found = Vec::new();
        for machine in machines {
            for pane in machine.panes() {
                let finished = matches!(pane.facts().status, AgentStatus::Done | AgentStatus::Idle);
                if finished
                    && let Some(home) = self.speaks_for(machine, pane)
                    && tells_alone(machine, home)
                    && self
                        .pane_of(machine, home)
                        .is_some_and(|commander| shown.contains(&commander))
                {
                    found.push(pane_key(&pane.id));
                }
            }
        }
        found
    }
}

/// Whether a commander can be what runs in a pane. Where the core says which command is in front, it has to be `dgrm` (the
/// core sees no pi in it, because `dgrm` draws its own window); where it says nothing, the pane has to hold a commander that
/// reports itself, or a pi.
fn runs_commander(pane: &Pane) -> bool {
    match pane
        .foreground
        .as_ref()
        .filter(|front| !front.argv.is_empty())
    {
        Some(front) => front.argv.iter().any(|word| names_dgrm(word)),
        None => matches!(pane.facts().agent, "dgrm" | "pi"),
    }
}

/// Whether a word of a command line is the start command of the commander, whichever folder it lies in, or the setup that
/// ends in it.
fn names_dgrm(word: &str) -> bool {
    word == SETUP_NAME
        || matches!(
            word.rsplit(['/', '\\']).next(),
            Some("dgrm" | "dgrm.js" | "dgrm.ts")
        )
}

/// The terminal of a space that has `dgrm` or its setup in front, also before the commander claimed the space: while there
/// is one, nothing offers a second start.
///
/// # Parameters
/// - `machine`: the machine as the world shows it now.
/// - `space`: the space's id.
///
/// # Returns
/// The key of its pane.
// TEST:commander::tests[a_setup_or_a_dgrm_in_front_is_a_commander_on_its_way]
pub fn on_its_way(machine: &Machine, space: &str) -> Option<String> {
    machine
        .workspace(space)?
        .tabs
        .iter()
        .flat_map(|tab| &tab.panes)
        .find(|pane| {
            pane.foreground
                .as_ref()
                .is_some_and(|front| front.argv.iter().any(|word| names_dgrm(word)))
        })
        .map(|pane| pane_key(&pane.id))
}

/// Whether a space was made by a commander for a worktree. `dgrm` refuses to start in such a space, so it is not offered there.
///
/// # Parameters
/// - `space`: the space's id; the commander makes it from the id of its own space, `.w` and a number.
// TEST:commander::tests[a_worktree_space_of_a_commander_is_told_by_its_id]
pub fn is_worktree_space(space: &str) -> bool {
    worktree_home(space).is_some()
}

/// The space whose commander made a space for a worktree.
///
/// # Parameters
/// - `space`: the space's id.
///
/// # Returns
/// The id of the commander's space; `None` for a space that no commander made.
// TEST:commander::tests[a_worktree_space_of_a_commander_is_told_by_its_id]
pub fn worktree_home(space: &str) -> Option<&str> {
    space
        .rsplit_once(".w")
        .filter(|(home, number)| {
            !home.is_empty() && !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())
        })
        .map(|(home, _)| home)
}

/// The space of the commander that started a pane's agent and directs it.
///
/// # Parameters
/// - `pane`: the pane.
///
/// # Returns
/// The id of that space; `None` for a pane no commander started.
// TEST:commander::tests[a_commander_directs_only_what_has_its_label]
pub fn home_of(pane: &Pane) -> Option<&str> {
    pane.labels.get(DIRECTED_LABEL).map(String::as_str)
}

/// How the agents a commander directs are doing. It directs only the pi agents it started itself, in its space or in a worktree
/// of it, and each of their terminals carries its label; any other agent of the space it can only look at.
///
/// # Parameters
/// - `machine`: the machine as the world shows it now.
/// - `space`: the id of the commander's space.
/// - `unseen`: which finished turns nobody has looked at.
///
/// # Returns
/// One level per agent, in the order the panes are listed.
// TEST:commander::tests[a_commander_directs_only_what_has_its_label]
pub fn directed(machine: &Machine, space: &str, unseen: &Unseen) -> Vec<Level> {
    machine
        .panes()
        .filter(|pane| home_of(pane) == Some(space))
        .filter_map(|pane| unseen.level(pane))
        .collect()
}

/// The title of a commander's row when it says more than the folder. For the core the commander is a shell, and a shell without
/// a name is called after its folder, which is no name for a commander.
///
/// # Parameters
/// - `title`: the title of its row.
/// - `folder`: the folder it is in.
///
/// # Returns
/// The title, or `None` when it is only the folder's.
// TEST:commander::tests[only_a_given_name_replaces_the_commanders_own]
pub fn given_title<'a>(title: &'a str, folder: &str) -> Option<&'a str> {
    (title != "shell" && title != folder_tail(folder)).then_some(title)
}

/// The agent that runs in a pane, as the details of the pane name it.
///
/// # Parameters
/// - `agent`: the agent's key from the core (`SHELL_AGENT` when it sees none).
/// - `commander`: whether the pane is the commander of its space. The core sees a shell or a pi there, and it is neither.
///
/// # Returns
/// The key, `dgrm` for a commander, or `None` for a plain terminal.
// TEST:commander::tests[the_commander_is_an_agent_called_dgrm]
pub fn agent_name(agent: &str, commander: bool) -> Option<&str> {
    if commander {
        return COMMANDER.run.first().copied();
    }
    (agent != SHELL_AGENT).then_some(agent)
}

/// Takes the commander out of the agents a machine can start: a space has at most one, so it has rows of its own.
///
/// # Parameters
/// - `found`: what the check found.
///
/// # Returns
/// The other agents in their order.
// TEST:commander::tests[the_commander_is_no_row_among_the_agents]
pub fn without_commander<'a>(found: &[&'a Agent]) -> Vec<&'a Agent> {
    found
        .iter()
        .copied()
        .filter(|agent| agent.key != COMMANDER.key)
        .collect()
}

/// The programs a commander needs that a machine does not have: pi, which `dgrm` is made of and directs, and `dgrm`.
///
/// # Parameters
/// - `found`: what the check of the machine found.
///
/// # Returns
/// Their names, in the order they are installed.
// TEST:commander::tests[what_a_commander_lacks_is_named]
pub fn missing(found: &[&Agent]) -> Vec<&'static str> {
    [("pi", "pi"), (COMMANDER.key, "dgrm")]
        .into_iter()
        .filter(|(key, _)| !found.iter().any(|agent| agent.key == *key))
        .map(|(_, name)| name)
        .collect()
}

/// What a space offers for its commander.
///
/// # Parameters
/// - `pane`: the pane of the commander that runs there ([`Commanders::pane_of`]).
/// - `found`: what the check of the machine found; `None` while it is not known.
/// - `local`: the machine is this computer, the only one Dogr installs on.
/// - `space`: the space's id.
// TEST:commander::tests[a_space_offers_what_can_be_done]
pub fn offer(pane: Option<String>, found: Option<&[&Agent]>, local: bool, space: &str) -> Offer {
    if let Some(pane) = pane {
        return Offer::Open(pane);
    }
    let Some(found) = found.filter(|_| !is_worktree_space(space)) else {
        return Offer::Nothing;
    };
    match missing(found) {
        lacks if lacks.is_empty() => Offer::Start,
        lacks if local => Offer::Install(lacks),
        _ => Offer::Unsupported,
    }
}

/// The command of a new terminal that brings a commander up.
///
/// # Parameters
/// - `local`: the machine is this computer. There the setup runs first: it installs what is missing after a yes (also pi's
///   login, which the check of the programs cannot see), updates a `dgrm` older than [`DGRM_OLDEST`] and becomes `dgrm`. Another machine only runs
///   `dgrm`.
// TEST:commander::tests[only_this_computer_runs_the_setup]
pub fn start_argv(local: bool) -> Vec<String> {
    if local {
        agents::launch_argv(&["sh", "-c", SETUP, SETUP_NAME, DGRM_OLDEST])
    } else {
        agents::launch_argv(COMMANDER.run)
    }
}

/// The command of a job of the setup script that needs no terminal, for the settings.
///
/// # Parameters
/// - `job`: `look` (prints what is on this computer), `newest` (prints the newest published version) or `install` (installs
///   or updates `dgrm` to that one and nothing else).
// TEST:commander::tests[the_look_says_what_is_there, the_newest_version_is_the_highest_plain_tag, the_install_of_the_settings_asks_nothing]
pub fn setup_argv(job: &str) -> Vec<String> {
    agents::run_argv(&["sh", "-c", SETUP, SETUP_NAME, DGRM_OLDEST, job])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing as t;
    use dogr_hc::agents::AGENTS;
    use dogr_hc::facts::AgentStatus;
    use dogr_shell::herdr::WatchedDocument;
    use dogr_shell::{Document, Foreground};
    use serde_json::{Value, json};

    /// A snapshot in which the machine `box` has this value in the document.
    fn snapshot(value: Value) -> DocumentSnapshot {
        DocumentSnapshot {
            epoch: 1,
            seq: 1,
            entries: vec![WatchedDocument {
                machine: t::machine_id("box"),
                name: COMMANDER_DOCUMENT.to_owned(),
                document: Some(Document { version: 1, value }),
            }],
        }
    }

    /// The claims of one snapshot alone.
    fn read(documents: &DocumentSnapshot) -> Commanders {
        let mut commanders = Commanders::default();
        commanders.receive(documents);
        commanders
    }

    /// The value `dgrm` writes (the test "spaces" of its `test/claim.test.ts` pins the same form) for a commander of `sp-1` in `t2`.
    fn claimed() -> Value {
        json!({"schema": SCHEMA, "spaces": {"sp-1": {"terminal": "t2", "pid": 7, "token": "made-up", "since": 0}}})
    }

    /// The machine `box` with the space `sp-1`, where `t1` is a shell and `t2` runs `agent`, and the space `sp-2` with a pi.
    fn machine(agent: &str) -> Machine {
        let pane = |id: &str, agent: &str| t::pane("box", id, agent, AgentStatus::Idle, "/w");
        t::machine(
            "box",
            vec![
                t::space(
                    "sp-1",
                    "/w",
                    vec![t::tab("a", vec![pane("t1", "shell"), pane("t2", agent)])],
                ),
                t::space("sp-2", "/w", vec![t::tab("b", vec![pane("t3", "pi")])]),
            ],
        )
    }

    #[test]
    fn the_commander_is_an_agent_called_dgrm() {
        assert_eq!(agent_name(SHELL_AGENT, true), Some("dgrm"));
        assert_eq!(agent_name("pi", true), Some("dgrm"));
        assert_eq!(agent_name("pi", false), Some("pi"));
        assert_eq!(agent_name(SHELL_AGENT, false), None);
    }

    #[test]
    fn a_commander_directs_only_what_has_its_label() {
        let labelled = |id: &str, home: &str| {
            let mut pane = t::pane("box", id, "pi", AgentStatus::Working, "/w");
            pane.labels
                .insert(DIRECTED_LABEL.to_owned(), home.to_owned());
            pane
        };
        let own = |id: &str, agent: &str| t::pane("box", id, agent, AgentStatus::Working, "/w");
        let machine = t::machine(
            "box",
            vec![
                // The user's own agents, a pi too, are not directed.
                t::space(
                    "sp-1",
                    "/w",
                    vec![t::tab(
                        "a",
                        vec![own("t1", "claude"), own("t2", "pi"), labelled("t3", "sp-1")],
                    )],
                ),
                // One in a worktree of the space, and one of another commander.
                t::space(
                    "sp-1.w1",
                    "/w1",
                    vec![t::tab("b", vec![labelled("t4", "sp-1")])],
                ),
                t::space(
                    "sp-2",
                    "/v",
                    vec![t::tab("c", vec![labelled("t5", "sp-2")])],
                ),
            ],
        );
        assert_eq!(directed(&machine, "sp-1", &Unseen::new()).len(), 2);
        assert!(directed(&machine, "sp-3", &Unseen::new()).is_empty());
    }

    #[test]
    fn a_commander_speaks_for_its_agents_while_it_says_what_it_does() {
        let commanders = read(&snapshot(claimed()));
        // The commander is `t2` in `sp-1`; its agent is in a worktree of that space.
        let world = |agent: &str, status: AgentStatus| {
            let mut directed = t::pane("box", "t8", "pi", AgentStatus::Done, "/w1");
            (directed.labels).insert(DIRECTED_LABEL.to_owned(), "sp-1".to_owned());
            let own = t::pane("box", "t9", "pi", AgentStatus::Done, "/w1");
            let commander = t::pane("box", "t2", agent, status, "/w");
            t::machine(
                "box",
                vec![
                    t::space("sp-1", "/w", vec![t::tab("a", vec![commander])]),
                    t::space("sp-1.w1", "/w1", vec![t::tab("b", vec![directed, own])]),
                ],
            )
        };
        let spoken = |machine: &Machine| -> Vec<Option<String>> {
            let panes = &machine.workspaces[1].tabs[0].panes;
            let home = |pane| commanders.speaks_for(machine, pane).map(str::to_owned);
            panes.iter().map(home).collect()
        };
        let quiet = [Some("sp-1".to_owned()), None];
        assert_eq!(spoken(&world("dgrm", AgentStatus::Working)), quiet);
        assert_eq!(spoken(&world("dgrm", AgentStatus::Idle)), quiet);
        // One that reports nothing, and a terminal whose commander has ended.
        assert_eq!(spoken(&world("dgrm", AgentStatus::Unknown)), [None, None]);
        assert_eq!(spoken(&world("shell", AgentStatus::Unknown)), [None, None]);
    }

    #[test]
    fn a_look_at_the_commander_is_a_look_at_its_finished_agents() {
        let commanders = read(&snapshot(claimed()));
        // The commander is `t2` in `sp-1`; it directs `t3` there and `t4` to `t6` in a worktree. `t7` is the person's own.
        let world = |commander: AgentStatus, agents: AgentStatus| {
            let directed = |id: &str, status: AgentStatus| {
                let mut pane = t::pane("box", id, "pi", status, "/w");
                (pane.labels).insert(DIRECTED_LABEL.to_owned(), "sp-1".to_owned());
                pane
            };
            let home = vec![
                t::pane("box", "t2", "dgrm", commander, "/w"),
                directed("t3", agents),
            ];
            let worktree = vec![
                directed("t4", agents),
                directed("t5", AgentStatus::Working),
                directed("t6", AgentStatus::Blocked),
                t::pane("box", "t7", "pi", agents, "/w"),
            ];
            vec![t::machine(
                "box",
                vec![
                    t::space("sp-1", "/w", vec![t::tab("a", home)]),
                    t::space("sp-1.w1", "/w", vec![t::tab("b", worktree)]),
                ],
            )]
        };
        let key = |id: &str| t::pane_key("box", id);
        let on_show = [key("t2")];
        let both = vec![key("t3"), key("t4")];
        let done = world(AgentStatus::Working, AgentStatus::Done);
        assert_eq!(commanders.seen_through(&done, &on_show, |_, _| true), both);
        // Some programs end a turn on `idle`.
        let idle = world(AgentStatus::Idle, AgentStatus::Idle);
        assert_eq!(commanders.seen_through(&idle, &on_show, |_, _| true), both);
        // The commander is not on the screen, its agents tell of themselves, or it says nothing about them.
        let none: Vec<String> = Vec::new();
        let other = [key("t7")];
        assert_eq!(commanders.seen_through(&done, &other, |_, _| true), none);
        assert_eq!(commanders.seen_through(&done, &on_show, |_, _| false), none);
        let silent = world(AgentStatus::Unknown, AgentStatus::Done);
        assert_eq!(
            commanders.seen_through(&silent, &on_show, |_, _| true),
            none
        );

        // The dots in the commander's box: both finishes are news until the commander is looked at.
        let mut unseen = Unseen::new();
        unseen.update(&world(AgentStatus::Working, AgentStatus::Working), None);
        unseen.update(&done, None);
        let ready = |unseen: &Unseen| {
            let levels = directed(&done[0], "sp-1", unseen);
            levels.iter().filter(|l| **l == Level::Ready).count()
        };
        assert_eq!(ready(&unseen), 2);
        for pane in commanders.seen_through(&done, &on_show, |_, _| true) {
            unseen.see(&pane);
        }
        assert_eq!(ready(&unseen), 0);
    }

    #[test]
    fn only_a_given_name_replaces_the_commanders_own() {
        assert_eq!(given_title("work", "/code/work"), None);
        assert_eq!(given_title("shell", ""), None);
        assert_eq!(given_title("Boss", "/code/work"), Some("Boss"));
    }

    #[test]
    fn a_claim_names_the_pane_of_its_space() {
        let commanders = read(&snapshot(claimed()));
        let key = t::pane_key("box", "t2");
        assert_eq!(
            commanders.pane_of(&machine("pi"), "sp-1"),
            Some(key.clone())
        );
        assert_eq!(commanders.pane_of(&machine("pi"), "sp-2"), None);
        assert!(commanders.marks(&machine("pi"), &key));
        assert!(!commanders.marks(&machine("pi"), &t::pane_key("box", "t3")));
        // The same ids on another machine are other panes.
        assert!(!commanders.marks(&machine("pi"), &t::pane_key("this", "t2")));
    }

    #[test]
    fn a_claim_does_not_mark_a_pane_of_another_space() {
        // `sp-1` was claimed by `t3`, which is in `sp-2` now.
        let mut moved = claimed();
        moved["spaces"]["sp-1"]["terminal"] = json!("t3");
        let commanders = read(&snapshot(moved));
        assert!(!commanders.marks(&machine("pi"), &t::pane_key("box", "t3")));
    }

    #[test]
    fn a_claim_that_was_left_behind_does_not_count() {
        let commanders = read(&snapshot(claimed()));
        assert_eq!(commanders.pane_of(&machine("shell"), "sp-1"), None);
        assert_eq!(commanders.pane_of(&t::machine("box", vec![]), "sp-1"), None);
    }

    #[test]
    fn a_dgrm_the_core_sees_no_agent_in_is_the_commander() {
        // `dgrm` draws a window of its own, so the core sees a plain program in its terminal and no pi.
        let commanders = read(&snapshot(claimed()));
        let mut world = machine("shell");
        world.workspaces[0].tabs[0].panes[1].foreground = Some(Foreground {
            name: Some("node".to_owned()),
            argv: vec!["node".to_owned(), "/home/u/.local/bin/dgrm".to_owned()],
            cwd: None,
            pid: None,
        });
        assert_eq!(
            commanders.pane_of(&world, "sp-1"),
            Some(t::pane_key("box", "t2"))
        );
    }

    #[test]
    fn a_document_of_another_form_is_not_read() {
        let mut newer = claimed();
        newer["schema"] = json!("dogr-pi-commander.claims/2");
        for value in [Value::Null, json!({}), newer] {
            assert_eq!(read(&snapshot(value)), Commanders::default());
        }
        let mut other = snapshot(claimed());
        other.entries[0].name = "dogr-seen".to_owned();
        assert_eq!(read(&other), Commanders::default());
        other.entries[0].document = None;
        assert_eq!(read(&other), Commanders::default());
    }

    #[test]
    fn a_claim_stays_while_its_document_cannot_be_read() {
        let mut commanders = read(&snapshot(claimed()));
        let known = commanders.clone();
        // The reading failed, and the machine's connection is gone for a moment.
        let mut missed = snapshot(claimed());
        missed.entries[0].document = None;
        commanders.receive(&missed);
        assert_eq!(commanders, known);
        missed.entries.clear();
        commanders.receive(&missed);
        assert_eq!(commanders, known);
        // It still counts only while `dgrm` runs there.
        assert!(commanders.pane_of(&machine("pi"), "sp-1").is_some());
        assert_eq!(commanders.pane_of(&machine("shell"), "sp-1"), None);
        // What was read replaces it, but only for its own machine.
        let mut other = snapshot(json!({"schema": SCHEMA, "spaces": {}}));
        other.entries[0].machine = t::machine_id("other");
        commanders.receive(&other);
        assert_eq!(commanders, known);
        commanders.receive(&snapshot(json!({"schema": SCHEMA, "spaces": {}})));
        assert_eq!(commanders, Commanders::default());
    }

    #[test]
    fn a_terminal_of_another_machine_has_its_name_in_front() {
        // The core of this computer calls a terminal of `box` `box/t2`; `dgrm` runs on `box` and wrote `t2`.
        let pane = |id: &str, agent: &str| t::pane("box", id, agent, AgentStatus::Idle, "/w");
        let remote = t::machine(
            "box",
            vec![t::space(
                "sp-1",
                "/w",
                vec![t::tab(
                    "a",
                    vec![pane("box/t1", "shell"), pane("box/t2", "pi")],
                )],
            )],
        );
        let key = t::pane_key("box", "box/t2");
        assert_eq!(
            read(&snapshot(claimed())).pane_of(&remote, "sp-1"),
            Some(key)
        );
    }

    #[test]
    fn another_program_in_the_commanders_terminal_is_no_commander() {
        let commanders = read(&snapshot(claimed()));
        assert_eq!(commanders.pane_of(&machine("claude"), "sp-1"), None);
        // A pi is what `dgrm` runs, so the command line in front tells the commander from a pi the person started.
        let found = |argv: &[&str]| {
            let mut world = machine("pi");
            world.workspaces[0].tabs[0].panes[1].foreground = Some(Foreground {
                name: Some("node".to_owned()),
                argv: argv.iter().map(|word| (*word).to_owned()).collect(),
                cwd: None,
                pid: None,
            });
            commanders.pane_of(&world, "sp-1").is_some()
        };
        assert!(!found(&["node", "/usr/bin/pi"]));
        assert!(!found(&["node", "/w/dgrm/bin/pi"]));
        assert!(found(&["node", "/opt/homebrew/bin/dgrm"]));
        // The shell that started it can be in front instead, with the words of the command after its script.
        assert!(found(&["sh", "-c", "\"$@\"; exec sh -i", "sh", "dgrm"]));
        // A core that gives no command line.
        assert!(found(&[]));
    }

    #[test]
    fn a_worktree_space_of_a_commander_is_told_by_its_id() {
        assert!(is_worktree_space("sp-1.w12"));
        for id in ["sp-1", "sp-1.w", "sp-1.wx", ".w1", "sp.w1x"] {
            assert!(!is_worktree_space(id), "{id}");
        }
    }

    #[test]
    fn the_commander_is_no_row_among_the_agents() {
        assert_eq!(without_commander(&[&AGENTS[2], &COMMANDER]), [&AGENTS[2]]);
        assert_eq!(without_commander(&[&AGENTS[0]]), [&AGENTS[0]]);
    }

    /// The row of pi in the table of agents.
    fn pi() -> &'static Agent {
        AGENTS.iter().find(|agent| agent.key == "pi").unwrap()
    }

    #[test]
    fn what_a_commander_lacks_is_named() {
        assert_eq!(missing(&[]), ["pi", "dgrm"]);
        assert_eq!(missing(&[pi()]), ["dgrm"]);
        assert_eq!(missing(&[&COMMANDER]), ["pi"]);
        assert!(missing(&[pi(), &COMMANDER]).is_empty());
    }

    #[test]
    fn a_space_offers_what_can_be_done() {
        let all: &[&Agent] = &[pi(), &COMMANDER];
        let pane = Some("key".to_owned());
        assert_eq!(
            offer(pane, None, false, "sp-1.w1"),
            Offer::Open("key".into())
        );
        assert_eq!(offer(None, Some(all), false, "sp-1"), Offer::Start);
        assert_eq!(
            offer(None, Some(&[]), true, "sp-1"),
            Offer::Install(vec!["pi", "dgrm"])
        );
        assert_eq!(offer(None, Some(&[]), false, "sp-1"), Offer::Unsupported);
        assert_eq!(offer(None, None, true, "sp-1"), Offer::Nothing);
        assert_eq!(offer(None, Some(all), true, "sp-1.w1"), Offer::Nothing);
    }

    #[test]
    fn only_this_computer_runs_the_setup() {
        assert!(start_argv(true).iter().any(|word| word == SETUP_NAME));
        assert!(start_argv(true).ends_with(&[SETUP_NAME.to_owned(), DGRM_OLDEST.to_owned()]));
        assert!(!start_argv(false).iter().any(|word| word == SETUP_NAME));
        assert!(start_argv(false).iter().any(|word| word == "dgrm"));
    }

    #[test]
    fn a_setup_or_a_dgrm_in_front_is_a_commander_on_its_way() {
        // `sp-1` with a pane whose terminal has these words in front.
        let with = |argv: &[&str]| {
            let mut world = machine("shell");
            world.workspaces[0].tabs[0].panes[1].foreground = Some(Foreground {
                name: Some("sh".to_owned()),
                argv: argv.iter().map(|word| (*word).to_owned()).collect(),
                cwd: None,
                pid: None,
            });
            on_its_way(&world, "sp-1")
        };
        let starting = Some(t::pane_key("box", "t2"));
        let setup = [
            "sh", "-lc", "\"$@\"", "sh", "sh", "-c", "…", SETUP_NAME, "abc",
        ];
        assert_eq!(with(&setup), starting);
        assert_eq!(with(&["node", "/usr/local/bin/dgrm"]), starting);
        assert_eq!(with(&["sh", "-li"]), None);
        assert_eq!(on_its_way(&machine("shell"), "sp-1"), None);
        assert_eq!(on_its_way(&machine("shell"), "no such space"), None);
    }

    /// The oldest version that will do, as the setup is told.
    #[cfg(unix)]
    const OLDEST: &str = "0.2.0";

    /// The newest version in [`TAGS`].
    #[cfg(unix)]
    const NEWEST: &str = "0.10.0";

    /// The branches and tags of dogr-pi-commander, as git's own list has them: the lengths in front, a tag with a note
    /// (listed twice), tags that are no plain version, and an order that is not that of the versions.
    #[cfg(unix)]
    const TAGS: &str = "001e# service=git-upload-pack
0000015900aa HEADmulti_ack symref=HEAD:refs/heads/main
003d00aa refs/heads/v9.9.9
003e00aa refs/tags/v0.10.0
004100aa refs/tags/v0.10.0^{}
003e00aa refs/tags/v0.11.0-beta
003e00aa refs/tags/v0.2.0
003e00aa refs/tags/v0.9.4
003e00aa refs/tags/v1.0
0000";

    /// An installer that makes the newest version the current one.
    #[cfg(unix)]
    const UPDATE: &str =
        "[ \"$1\" = v0.10.0 ] && ln -sfn v0.10.0 \"$HOME/.local/share/dogr-pi-commander/current\"";

    /// A scratch computer for the setup script: its own home folder, and in front of the system's programs only the
    /// stand-ins that a test puts there.
    #[cfg(unix)]
    struct Computer(std::path::PathBuf);

    #[cfg(unix)]
    impl Computer {
        /// Makes an empty one.
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("dogr-setup-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("bin")).unwrap();
            Self(dir)
        }

        /// Puts a shell script into the folder of stand-ins.
        fn program(&self, name: &str, body: &str) {
            let path = self.0.join("bin").join(name);
            dogr_platform::script::write_script(&path, &format!("#!/bin/sh\n{body}\n")).unwrap();
        }

        /// The stand-ins of a computer that has everything; pi can use a model when `login` is there.
        fn complete(&self) {
            self.program("node", "echo v22.19.0");
            // The setup waits only where something has to be read.
            self.program("sleep", "echo paused");
            self.program(
                "pi",
                r#"case $1 in
  --version) echo 1.11.0 ;;
  --list-models) echo asked >>"$HOME/log"; [ -e "$HOME/login" ] && echo provider ;;
  *) echo pi-opened >>"$HOME/log"; : >"$HOME/login" ;;
esac"#,
            );
            self.program("dgrm", &Self::dgrm(OLDEST));
        }

        /// The text of a `dgrm` of this version; an empty one is 0.1.0, which refuses the question for its version.
        fn dgrm(version: &str) -> String {
            let answer = if version.is_empty() {
                "exit 1".to_owned()
            } else {
                format!("echo dgrm {version}")
            };
            format!("case ${{1-}} in --version) {answer} ;; *) echo dgrm-started {version} ;; esac")
        }

        /// Puts a version of `dgrm` where its installer puts it, without making it the current one.
        fn version_folder(&self, version: &str) {
            let folder = (self.0.join(".local/share/dogr-pi-commander"))
                .join(format!("v{version}"))
                .join("bin");
            std::fs::create_dir_all(&folder).unwrap();
            let text = format!("#!/bin/sh\n{}\n", Self::dgrm(version));
            dogr_platform::script::write_script(&folder.join("dgrm.js"), &text).unwrap();
            let told = if version.is_empty() { "0.1.0" } else { version };
            let package = format!("{{\n  \"name\": \"x\",\n  \"version\": \"{told}\"\n}}\n");
            std::fs::write(folder.join("../package.json"), package).unwrap();
        }

        /// Installs a version of `dgrm` with the links its installer makes, in place of the stand-in of [`Self::complete`].
        fn installed(&self, version: &str) {
            use std::os::unix::fs::symlink;
            let _ = std::fs::remove_file(self.0.join("bin/dgrm"));
            self.version_folder(version);
            let place = self.0.join(".local/share/dogr-pi-commander");
            symlink(format!("v{version}"), place.join("current")).unwrap();
            std::fs::create_dir_all(self.0.join(".local/bin")).unwrap();
            symlink(
                place.join("current/bin/dgrm.js"),
                self.0.join(".local/bin/dgrm"),
            )
            .unwrap();
        }

        /// Puts a `curl` there that knows [`TAGS`] and whose installer of `dgrm` is this script. It writes down what it was
        /// asked for.
        fn installer(&self, script: &str) {
            let body = format!(
                "case $* in\n*/info/refs*) echo tags >>\"$HOME/log\"; cat <<'END'\n{TAGS}\nEND\n;;\n\
                 */v{NEWEST}/install.sh) echo installer >>\"$HOME/log\"; cat <<'END'\n{script}\nEND\n;;\n\
                 *) exit 22 ;;\nesac"
            );
            self.program("curl", &body);
        }

        /// Writes the file that pi has after a login.
        fn logged_in(&self) {
            std::fs::create_dir_all(self.0.join(".pi/agent")).unwrap();
            std::fs::write(self.0.join(".pi/agent/auth.json"), "{\"made-up\":1}").unwrap();
        }

        /// What the stand-ins wrote down.
        fn log(&self) -> String {
            std::fs::read_to_string(self.0.join("log")).unwrap_or_default()
        }

        /// Runs the setup with this typed at it.
        ///
        /// # Returns
        /// Whether it ended well, and what it printed.
        fn set_up(&self, typed: &str) -> (bool, String) {
            self.run(&[], typed)
        }

        /// Runs the setup with this job after the version, and with this typed at it.
        ///
        /// # Returns
        /// Whether it ended well, and what it printed.
        fn run(&self, job: &[&str], typed: &str) -> (bool, String) {
            use std::io::Write;
            use std::process::{Command, Stdio};
            let mut child = Command::new("/bin/sh")
                .args(["-c", SETUP, SETUP_NAME, OLDEST])
                .args(job)
                .env_clear()
                .env("HOME", &self.0)
                .env("SHELL", "/bin/sh")
                .env(
                    "PATH",
                    format!("{}:/usr/bin:/bin", self.0.join("bin").display()),
                )
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            // A script that does not ask may be gone before this is written.
            let _ = child.stdin.take().unwrap().write_all(typed.as_bytes());
            let done = child.wait_with_output().unwrap();
            let printed = String::from_utf8_lossy(&done.stdout).into_owned()
                + &String::from_utf8_lossy(&done.stderr);
            (done.status.success(), printed)
        }
    }

    #[cfg(unix)]
    impl Drop for Computer {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_setup_starts_what_is_there_without_asking() {
        let computer = Computer::new("there");
        computer.complete();
        computer.logged_in();
        let (well, printed) = computer.set_up("");
        assert!(well, "{printed}");
        assert_eq!(printed.trim(), "dgrm-started 0.2.0");
        // pi was not even asked for its models.
        assert_eq!(computer.log(), "");
    }

    #[cfg(unix)]
    #[test]
    fn the_setup_asks_for_a_login_where_pi_has_no_model() {
        // No file of a login yet, and the empty one that pi writes before anybody logged in.
        for (name, left) in [("login", None), ("empty-login", Some("{}"))] {
            let computer = Computer::new(name);
            computer.complete();
            if let Some(left) = left {
                std::fs::create_dir_all(computer.0.join(".pi/agent")).unwrap();
                std::fs::write(computer.0.join(".pi/agent/auth.json"), left).unwrap();
            }
            let (well, printed) = computer.set_up("");
            assert!(well, "{printed}");
            assert!(
                printed.contains("/login") && printed.contains("dgrm-started"),
                "{printed}"
            );
            assert_eq!(computer.log(), "asked\npi-opened\nasked\n");
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_setup_installs_what_is_missing_after_a_yes() {
        let computer = Computer::new("install");
        // Nothing is there but a `curl` whose "installers" put the stand-ins where the real ones put the programs.
        computer.complete();
        std::fs::rename(computer.0.join("bin"), computer.0.join("kit")).unwrap();
        std::fs::create_dir_all(computer.0.join("bin")).unwrap();
        computer.program(
            "curl",
            r#"for url; do :; done
echo "curl $url" >>"$HOME/log"
case $url in
  https://pi.dev/install.sh) echo 'mkdir -p "$HOME/.local/bin"; cp "$HOME/kit/pi" "$HOME/kit/node" "$HOME/.local/bin/"' ;;
  *info/refs*) echo '003e00aa refs/tags/v0.2.0' ;;
  */v0.2.0/install.sh) echo '[ "$1" = v0.2.0 ] && cp "$HOME/kit/dgrm" "$HOME/.local/bin/"' ;;
esac"#,
        );
        let (well, printed) = computer.set_up("y\n");
        assert!(well, "{printed}");
        assert!(
            printed.contains("Install now?") && printed.contains("dgrm-started"),
            "{printed}"
        );
        assert!(computer.log().starts_with("curl https://pi.dev/install.sh\ncurl https://github.com/mithyer/dogr-pi-commander/info/refs?service=git-upload-pack\ncurl https://raw.githubusercontent.com/mithyer/dogr-pi-commander/v0.2.0/install.sh\n"), "{}", computer.log());
        // The login shell of this computer does not look where they were put.
        let line = format!("export PATH=\"{}/.local/bin:", computer.0.display());
        assert!(printed.contains(&line), "{printed}");
    }

    #[cfg(unix)]
    #[test]
    fn the_setup_prefers_the_installers_node_to_an_old_one() {
        let computer = Computer::new("old-node");
        computer.complete();
        computer.program(
            "dgrm",
            r#"[ "${1-}" = --version ] && echo dgrm 0.2.0 || echo "dgrm-started $(node --version)""#,
        );
        std::fs::rename(computer.0.join("bin"), computer.0.join("kit")).unwrap();
        std::fs::create_dir_all(computer.0.join("bin")).unwrap();
        // The person's own Node.js is too old, and pi's installer puts a new one into a folder of its own.
        computer.program("node", "echo v18.12.1");
        computer.program(
            "curl",
            r#"for url; do :; done
case $url in
  https://pi.dev/install.sh) echo 'new="$HOME/.local/share/pi-node/current/bin"; mkdir -p "$new" "$HOME/.local/bin"; cp "$HOME/kit/node" "$new/"; cp "$HOME/kit/pi" "$HOME/.local/bin/"' ;;
  *info/refs*) echo '003e00aa refs/tags/v0.2.0' ;;
  */install.sh) echo 'cp "$HOME/kit/dgrm" "$HOME/.local/bin/"' ;;
esac"#,
        );
        let (well, printed) = computer.set_up("y\n");
        assert!(well, "{printed}");
        assert!(printed.contains("dgrm-started v22.19.0"), "{printed}");
        // The next time everything is there, and nothing is asked.
        computer.logged_in();
        std::fs::rename(computer.0.join(".local/bin/pi"), computer.0.join("bin/pi")).unwrap();
        std::fs::rename(
            computer.0.join(".local/bin/dgrm"),
            computer.0.join("bin/dgrm"),
        )
        .unwrap();
        let (well, printed) = computer.set_up("");
        assert!(well, "{printed}");
        assert_eq!(printed.trim(), "dgrm-started v22.19.0");
    }

    #[cfg(unix)]
    #[test]
    fn the_setup_installs_nothing_without_a_yes() {
        let computer = Computer::new("no");
        computer.program("curl", r#"echo curl >>"$HOME/log""#);
        for typed in ["n\n", "\n", ""] {
            let (well, printed) = computer.set_up(typed);
            assert!(!well, "{printed}");
            assert!(printed.contains("nothing was installed"), "{printed}");
        }
        assert_eq!(computer.log(), "");
    }

    #[cfg(unix)]
    #[test]
    fn the_setup_updates_an_older_dgrm_before_it_starts() {
        for old in ["0.1.9", ""] {
            let computer = Computer::new(&format!("update-{old}"));
            computer.complete();
            computer.logged_in();
            computer.installed(old);
            computer.version_folder(NEWEST);
            computer.installer(UPDATE);
            let (well, printed) = computer.set_up("");
            assert!(well, "{printed}");
            assert!(printed.contains("Updating dgrm"), "{printed}");
            // It gets the newest one and not only the oldest that will do.
            assert!(printed.ends_with("dgrm-started 0.10.0\n"), "{printed}");
            // The next start has nothing to update.
            let (_, printed) = computer.set_up("");
            assert_eq!(printed.trim(), "dgrm-started 0.10.0");
            assert_eq!(computer.log(), "tags\ninstaller\n");
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_setup_starts_the_old_dgrm_when_the_update_fails() {
        // An installer that fails, one that changes nothing, and a Ctrl+C, which reaches the setup, too.
        for (name, script) in [
            ("fails", "echo no space left >&2; exit 1"),
            ("nothing", ":"),
            ("stopped", "kill -INT $PPID; exit 130"),
        ] {
            let computer = Computer::new(name);
            computer.complete();
            computer.logged_in();
            computer.installed("0.1.9");
            computer.installer(script);
            let (well, printed) = computer.set_up("");
            assert!(well, "{name}: {printed}");
            assert!(printed.contains("was not updated"), "{name}: {printed}");
            assert!(printed.contains("paused"), "{name}: {printed}");
            assert!(printed.contains("dgrm-started 0.1.9"), "{name}: {printed}");
        }
        // No network.
        let computer = Computer::new("offline");
        computer.complete();
        computer.logged_in();
        computer.installed("0.1.9");
        computer.program("curl", "exit 6");
        let (well, printed) = computer.set_up("");
        assert!(well, "{printed}");
        assert!(printed.contains("dgrm-started 0.1.9"), "{printed}");
    }

    #[cfg(unix)]
    #[test]
    fn the_setup_leaves_a_dgrm_that_will_do_and_one_of_somebody_else() {
        // The oldest that will do starts at once, too: nobody waits for the network, and the window tells of the newer one.
        for version in [OLDEST, "0.9.4", "99.0.0"] {
            let enough = Computer::new(&format!("enough-{version}"));
            enough.complete();
            enough.logged_in();
            enough.installed(version);
            enough.installer(UPDATE);
            let (well, printed) = enough.set_up("");
            assert!(well, "{printed}");
            assert_eq!(printed.trim(), format!("dgrm-started {version}"));
            assert_eq!(enough.log(), "");
        }

        let other = Computer::new("somebody");
        other.complete();
        other.logged_in();
        other.program("dgrm", &Computer::dgrm("0.1.9"));
        other.installer(UPDATE);
        let (well, printed) = other.set_up("");
        assert!(well, "{printed}");
        assert!(printed.contains("Dogr did not install it"), "{printed}");
        assert!(printed.contains("dgrm-started 0.1.9"), "{printed}");
        assert_eq!(other.log(), "");
    }

    #[cfg(unix)]
    #[test]
    fn the_look_says_what_is_there() {
        let computer = Computer::new("look");
        let look = || {
            let (well, printed) = computer.run(&["look"], "");
            assert!(well, "{printed}");
            printed.trim().to_owned()
        };
        assert_eq!(look(), "dogr-look[none|no|no|Node.js 22.19, pi 1.11.0]");
        computer.complete();
        assert_eq!(look(), "dogr-look[0.2.0|no|yes|]");
        computer.installed("");
        assert_eq!(look(), "dogr-look[0.1.0|yes|yes|]");
        // One of somebody else that does not tell its version.
        computer.program("dgrm", &Computer::dgrm(""));
        assert_eq!(look(), "dogr-look[|no|yes|]");
        // It neither installs anything nor asks pi for its models.
        assert_eq!(computer.log(), "");
    }

    #[cfg(unix)]
    #[test]
    fn the_newest_version_is_the_highest_plain_tag() {
        let computer = Computer::new("newest");
        computer.installer("");
        let (well, printed) = computer.run(&["newest"], "");
        assert!(well, "{printed}");
        assert_eq!(printed.trim(), "dogr-newest[0.10.0]");
        // No network, and an answer without a version.
        for answer in ["exit 6", "echo '<html>'"] {
            computer.program("curl", answer);
            let (well, printed) = computer.run(&["newest"], "");
            assert!(!well && !printed.contains("dogr-newest"), "{printed}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_install_of_the_settings_asks_nothing() {
        let computer = Computer::new("settings");
        computer.complete();
        // One that would do for a start: the button is there for the newest.
        computer.installed(OLDEST);
        computer.version_folder(NEWEST);
        computer.installer(UPDATE);
        for log in ["tags\ninstaller\n", "tags\ninstaller\ntags\n"] {
            let (well, printed) = computer.run(&["install"], "");
            assert!(well, "{printed}");
            // No commander starts, and the second time there is nothing to do.
            assert!(!printed.contains("dgrm-started"), "{printed}");
            assert_eq!(computer.log(), log);
        }
        let (_, printed) = computer.run(&["look"], "");
        assert_eq!(printed.trim(), "dogr-look[0.10.0|yes|yes|]");

        // One that Dogr did not install stays.
        computer.program("dgrm", &Computer::dgrm("0.1.9"));
        let (well, printed) = computer.run(&["install"], "");
        assert!(
            !well && printed.contains("not installed by Dogr"),
            "{printed}"
        );

        // A failure is told, with what the installer said.
        let computer = Computer::new("settings-fails");
        computer.complete();
        std::fs::remove_file(computer.0.join("bin/dgrm")).unwrap();
        computer.installer("echo no space left >&2; exit 1");
        let (well, printed) = computer.run(&["install"], "");
        assert!(!well && printed.contains("no space left"), "{printed}");
    }
}
