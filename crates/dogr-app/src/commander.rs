//! Which space has a commander: a pi started with `dgrm` (dogr-pi-commander) that directs the other agents of its space.
//!
//! The start command writes what it claims into one document per machine (`dogr_hc::feed::COMMANDER_DOCUMENT`), and this
//! module reads it out of the watch's snapshot. The window never writes the document: `dgrm` alone decides who gets a space,
//! also when two are started at the same moment. A claim can stay behind when the commander was killed, so a claim counts here
//! only while its terminal still runs an agent.
// TEST:commander::tests (this file)
use crate::identity::{machine_key, pane_key_in};
use crate::seen_share::local_address;
use crate::world_view::{MachineView, PaneView};
use dogr_hc::agents::{Agent, COMMANDER};
use dogr_hc::facts::SHELL_AGENT;
use dogr_hc::feed::COMMANDER_DOCUMENT;
use dogr_shell::Machine;
use dogr_shell::herdr::DocumentSnapshot;
use serde::Deserialize;
use std::collections::HashMap;

/// The form of the document this Dogr can read (`SCHEMA` in `src/claim.ts` of dogr-pi-commander).
const SCHEMA: &str = "dogr-pi-commander.claims/1";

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
    /// The key of the commander's pane, by the key of the machine and the id of the space.
    panes: HashMap<(String, String), String>,
}

impl Commanders {
    /// Whether a pane is named in a claim.
    ///
    /// # Parameters
    /// - `pane`: the pane's key. The caller also makes sure that an agent runs in it (see the top of this file).
    // TEST:commander::tests[a_claim_names_the_pane_of_its_space]
    pub fn holds(&self, pane: &str) -> bool {
        self.panes.values().any(|key| key == pane)
    }

    /// The commander of a space.
    ///
    /// # Parameters
    /// - `machine`: the machine as the world shows it now.
    /// - `space`: the space's id.
    ///
    /// # Returns
    /// The key of its pane; `None` when nobody claimed the space or when the claim was left behind (the terminal is gone, is in
    /// another space, or is back at its shell).
    // TEST:commander::tests[a_claim_names_the_pane_of_its_space, a_claim_that_was_left_behind_does_not_count]
    pub fn pane_of(&self, machine: &Machine, space: &str) -> Option<&str> {
        let key = self.panes.get(&(machine.key(), space.to_owned()))?;
        machine
            .workspace(space)?
            .tabs
            .iter()
            .flat_map(|tab| &tab.panes)
            .any(|pane| pane.key_is(key) && pane.facts().agent != SHELL_AGENT)
            .then_some(key.as_str())
    }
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
    let mut panes = HashMap::new();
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
            let pane = pane_key_in(&machine, local_address(&claim.terminal));
            panes.insert((machine.clone(), space), pane);
        }
    }
    Commanders { panes }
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

/// Takes the commander out of the agents a machine can start.
///
/// # Parameters
/// - `found`: what the check found.
///
/// # Returns
/// Whether the commander is among them, and the others in their order.
// TEST:commander::tests[the_commander_is_no_row_among_the_agents]
pub fn split_off<'a>(found: &[&'a Agent]) -> (bool, Vec<&'a Agent>) {
    let others: Vec<_> = found
        .iter()
        .copied()
        .filter(|agent| agent.key != COMMANDER.key)
        .collect();
    (others.len() < found.len(), others)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing as t;
    use dogr_hc::agents::AGENTS;
    use dogr_hc::facts::AgentStatus;
    use dogr_shell::Document;
    use dogr_shell::herdr::WatchedDocument;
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
    fn a_claim_names_the_pane_of_its_space() {
        let commanders = read(&snapshot(claimed()));
        let key = t::pane_key("box", "t2");
        assert_eq!(
            commanders.pane_of(&machine("pi"), "sp-1"),
            Some(key.as_str())
        );
        assert_eq!(commanders.pane_of(&machine("pi"), "sp-2"), None);
        assert!(commanders.holds(&key));
        assert!(!commanders.holds(&t::pane_key("box", "t3")));
        // The same ids on another machine are other panes.
        assert!(!commanders.holds(&t::pane_key("this", "t2")));
    }

    #[test]
    fn a_claim_that_was_left_behind_does_not_count() {
        let commanders = read(&snapshot(claimed()));
        assert_eq!(commanders.pane_of(&machine("shell"), "sp-1"), None);
        assert_eq!(commanders.pane_of(&t::machine("box", vec![]), "sp-1"), None);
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
    fn a_worktree_space_of_a_commander_is_told_by_its_id() {
        assert!(is_worktree_space("sp-1.w12"));
        for id in ["sp-1", "sp-1.w", "sp-1.wx", ".w1", "sp.w1x"] {
            assert!(!is_worktree_space(id), "{id}");
        }
    }

    #[test]
    fn the_commander_is_no_row_among_the_agents() {
        assert_eq!(
            split_off(&[&AGENTS[1], &COMMANDER]),
            (true, vec![&AGENTS[1]])
        );
        assert_eq!(split_off(&[&AGENTS[0]]), (false, vec![&AGENTS[0]]));
    }
}
