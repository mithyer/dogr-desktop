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
use dogr_hc::facts::SHELL_AGENT;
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

/// The commit of dogr-pi-commander whose `install.sh` installs `dgrm` on a computer that has none.
const DGRM_COMMIT: &str = "5055be9fd308b551731a7acca112ee3bb0043cb3";

/// Says what a commander needs and this computer lacks, installs it after a yes, and becomes `dgrm`.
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
}

/// Whether a commander can be what runs in a pane. Where the core says which command is in front, it has to be `dgrm` (the
/// core sees no agent in it, because `dgrm` draws its own window); where it says nothing, the pane has to hold a pi.
fn runs_commander(pane: &Pane) -> bool {
    match pane
        .foreground
        .as_ref()
        .filter(|front| !front.argv.is_empty())
    {
        Some(front) => front.argv.iter().any(|word| names_dgrm(word)),
        None => pane.facts().agent == "pi",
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

/// Reads every machine's claims out of the watch's snapshot.
///
/// # Parameters
/// - `documents`: the documents of the last watch step.
///
/// # Returns
/// The claims. A machine whose document cannot be read, or has a form this Dogr does not know, has none: the mark is missing
/// then, and `dgrm` still refuses a second commander by itself.
// TEST:commander::tests[a_claim_names_the_pane_of_its_space, a_document_of_another_form_is_not_read]
pub fn read(documents: &DocumentSnapshot) -> Commanders {
    let mut terminals = HashMap::new();
    for entry in &documents.entries {
        if entry.name != COMMANDER_DOCUMENT {
            continue;
        }
        let Some(document) = &entry.document else {
            continue;
        };
        let Ok(wire) = serde_json::from_value::<Wire>(document.value.clone()) else {
            continue;
        };
        if wire.schema != SCHEMA {
            continue;
        }
        let machine = machine_key(&entry.machine);
        for (space, claim) in wire.spaces {
            let terminal = local_address(&claim.terminal).to_owned();
            terminals.insert((machine.clone(), space), terminal);
        }
    }
    Commanders { terminals }
}

/// Whether a space was made by a commander for a worktree. `dgrm` refuses to start in such a space, so it is not offered there.
///
/// # Parameters
/// - `space`: the space's id; the commander makes it from the id of its own space, `.w` and a number.
// TEST:commander::tests[a_worktree_space_of_a_commander_is_told_by_its_id]
pub fn is_worktree_space(space: &str) -> bool {
    space.rsplit_once(".w").is_some_and(|(home, number)| {
        !home.is_empty() && !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())
    })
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
        .filter(|pane| {
            pane.labels
                .get(DIRECTED_LABEL)
                .is_some_and(|home| home == space)
        })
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
///   login, which the check of the programs cannot see) and becomes `dgrm`. Another machine only runs `dgrm`.
// TEST:commander::tests[only_this_computer_runs_the_setup]
pub fn start_argv(local: bool) -> Vec<String> {
    if local {
        agents::launch_argv(&["sh", "-c", SETUP, SETUP_NAME, DGRM_COMMIT])
    } else {
        agents::launch_argv(COMMANDER.run)
    }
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
        assert!(start_argv(true).iter().any(|word| word == DGRM_COMMIT));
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
            use std::os::unix::fs::PermissionsExt;
            let path = self.0.join("bin").join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        /// The stand-ins of a computer that has everything; pi can use a model when `login` is there.
        fn complete(&self) {
            self.program("node", "echo v22.19.0");
            self.program(
                "pi",
                r#"case $1 in
  --version) echo 1.11.0 ;;
  --list-models) echo asked >>"$HOME/log"; [ -e "$HOME/login" ] && echo provider ;;
  *) echo pi-opened >>"$HOME/log"; : >"$HOME/login" ;;
esac"#,
            );
            self.program("dgrm", "echo dgrm-started");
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
            use std::io::Write;
            use std::process::{Command, Stdio};
            let mut child = Command::new("/bin/sh")
                .args(["-c", SETUP, SETUP_NAME, "abc123"])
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
        std::fs::create_dir_all(computer.0.join(".pi/agent")).unwrap();
        std::fs::write(computer.0.join(".pi/agent/auth.json"), "{\"made-up\":1}").unwrap();
        let (well, printed) = computer.set_up("");
        assert!(well, "{printed}");
        assert_eq!(printed.trim(), "dgrm-started");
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
            r#"echo "curl $2" >>"$HOME/log"
case $2 in
  https://pi.dev/install.sh) echo 'mkdir -p "$HOME/.local/bin"; cp "$HOME/kit/pi" "$HOME/kit/node" "$HOME/.local/bin/"' ;;
  */abc123/install.sh) echo '[ "$1" = abc123 ] && cp "$HOME/kit/dgrm" "$HOME/.local/bin/"' ;;
esac"#,
        );
        let (well, printed) = computer.set_up("y\n");
        assert!(well, "{printed}");
        assert!(
            printed.contains("Install now?") && printed.contains("dgrm-started"),
            "{printed}"
        );
        assert!(computer.log().starts_with("curl https://pi.dev/install.sh\ncurl https://raw.githubusercontent.com/mithyer/dogr-pi-commander/abc123/install.sh\n"), "{}", computer.log());
        // The login shell of this computer does not look where they were put.
        let line = format!("export PATH=\"{}/.local/bin:", computer.0.display());
        assert!(printed.contains(&line), "{printed}");
    }

    #[cfg(unix)]
    #[test]
    fn the_setup_prefers_the_installers_node_to_an_old_one() {
        let computer = Computer::new("old-node");
        computer.complete();
        computer.program("dgrm", r#"echo "dgrm-started $(node --version)""#);
        std::fs::rename(computer.0.join("bin"), computer.0.join("kit")).unwrap();
        std::fs::create_dir_all(computer.0.join("bin")).unwrap();
        // The person's own Node.js is too old, and pi's installer puts a new one into a folder of its own.
        computer.program("node", "echo v18.12.1");
        computer.program(
            "curl",
            r#"case $2 in
  https://pi.dev/install.sh) echo 'new="$HOME/.local/share/pi-node/current/bin"; mkdir -p "$new" "$HOME/.local/bin"; cp "$HOME/kit/node" "$new/"; cp "$HOME/kit/pi" "$HOME/.local/bin/"' ;;
  */install.sh) echo 'cp "$HOME/kit/dgrm" "$HOME/.local/bin/"' ;;
esac"#,
        );
        let (well, printed) = computer.set_up("y\n");
        assert!(well, "{printed}");
        assert!(printed.contains("dgrm-started v22.19.0"), "{printed}");
        // The next time everything is there, and nothing is asked.
        std::fs::create_dir_all(computer.0.join(".pi/agent")).unwrap();
        std::fs::write(computer.0.join(".pi/agent/auth.json"), "{\"made-up\":1}").unwrap();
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
}
