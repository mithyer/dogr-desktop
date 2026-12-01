//! "Done but not yet looked at": which agents finished a turn while nobody was looking at them.
//!
//! The iOS app gets this from the bridge (a pane that was active after the person last saw it). The desktop has no such
//! clock, so Dogr keeps it in memory: an agent that goes from working to done or idle while it is not the pane on the
//! screen stays marked until it is chosen once, or until it starts working again. The marks do not survive a restart
//! (the first version of the desktop app has no storage for them, see `docs/design.md`).

use std::collections::{HashMap, HashSet};

use dogr_hc::world::{AgentStatus, MachineWorld, Pane, SHELL_AGENT};

use crate::agent_dots::Level;

/// The marks, and the status of every pane the last time it was looked at, to see a change.
#[derive(Debug, Default)]
pub struct Unseen {
    /// The status of every pane at the last update, by address.
    last: HashMap<String, AgentStatus>,
    /// The panes that finished a turn out of sight.
    marked: HashSet<String>,
}

impl Unseen {
    /// An empty record: nothing is marked.
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes in a new picture of the world.
    ///
    /// A pane is marked when its program goes from working to done or idle and the pane is not the one on the screen.
    /// A mark goes when the pane is chosen, when its program works or waits again (a new turn), and when the pane is
    /// gone. Plain shells are never marked.
    ///
    /// # Parameters
    /// - `machines`: every machine of the world.
    /// - `selected`: the address of the pane that is on the screen, if any.
    ///
    /// # Returns
    /// `true` when the set of marks changed (the window must be drawn again).
    // TEST:unseen[a_finished_turn_out_of_sight_is_marked, the_chosen_pane_is_never_marked, a_new_turn_clears_the_mark, a_pane_that_is_gone_is_forgotten]
    pub fn update(&mut self, machines: &[MachineWorld], selected: Option<&str>) -> bool {
        let was = self.marked.clone();
        let mut present: HashSet<&str> = HashSet::new();
        for pane in machines
            .iter()
            .flat_map(|m| m.spaces.iter())
            .flat_map(|s| s.panes())
        {
            present.insert(pane.address.as_str());
            if pane.agent == SHELL_AGENT {
                self.last.remove(&pane.address);
                self.marked.remove(&pane.address);
                continue;
            }
            let previous = self.last.insert(pane.address.clone(), pane.status);
            match pane.status {
                // A new turn, or a question: whatever was finished before is old news.
                AgentStatus::Working | AgentStatus::Blocked => {
                    self.marked.remove(&pane.address);
                }
                AgentStatus::Done | AgentStatus::Idle => {
                    if previous == Some(AgentStatus::Working)
                        && selected != Some(pane.address.as_str())
                    {
                        self.marked.insert(pane.address.clone());
                    }
                }
                AgentStatus::Unknown => {}
            }
            if selected == Some(pane.address.as_str()) {
                self.marked.remove(&pane.address);
            }
        }
        // Panes that are gone take their record with them.
        self.last.retain(|a, _| present.contains(a.as_str()));
        self.marked.retain(|a| present.contains(a.as_str()));
        was != self.marked
    }

    /// The person looked at a pane (it was chosen).
    ///
    /// # Parameters
    /// - `address`: the pane's address.
    ///
    /// # Returns
    /// `true` when it was marked.
    pub fn see(&mut self, address: &str) -> bool {
        self.marked.remove(address)
    }

    /// Whether a pane finished a turn the person has not seen.
    ///
    /// # Parameters
    /// - `address`: the pane's address.
    pub fn is_unseen(&self, address: &str) -> bool {
        self.marked.contains(address)
    }

    /// The status a pane is drawn with: a finished turn that was seen rests as idle, as in the iOS app.
    ///
    /// # Parameters
    /// - `pane`: the pane.
    // TEST:unseen[a_finished_turn_that_was_seen_rests_as_idle]
    pub fn shown_status(&self, pane: &Pane) -> AgentStatus {
        if pane.agent != SHELL_AGENT
            && pane.status == AgentStatus::Done
            && !self.is_unseen(&pane.address)
        {
            AgentStatus::Idle
        } else {
            pane.status
        }
    }

    /// How urgent an agent is now: it needs the person, it finished unseen, it works, or it rests.
    ///
    /// # Parameters
    /// - `pane`: the pane.
    ///
    /// # Returns
    /// `None` for a plain shell, which is not an agent and has no urgency.
    // TEST:unseen[levels_follow_the_marks]
    pub fn level(&self, pane: &Pane) -> Option<Level> {
        if pane.agent == SHELL_AGENT {
            return None;
        }
        Some(match pane.status {
            AgentStatus::Blocked => Level::Needs,
            AgentStatus::Working => Level::Working,
            AgentStatus::Done | AgentStatus::Idle if self.is_unseen(&pane.address) => Level::Ready,
            _ => Level::Recent,
        })
    }
}

#[cfg(test)]
mod tests {
    use dogr_hc::world::{AgentStatus, MachineWorld, Pane, Space, Tab};

    use super::{Level, Unseen};

    /// One machine with one pane per given (address, agent, status).
    fn world(panes: &[(&str, &'static str, AgentStatus)]) -> Vec<MachineWorld> {
        let panes: Vec<Pane> = panes
            .iter()
            .map(|(address, agent, status)| Pane {
                address: (*address).into(),
                agent,
                status: *status,
                failed: false,
                cwd: String::new(),
                name: String::new(),
                title: String::new(),
                command: String::new(),
                since_ms: 0,
                cols: 0,
                rows: 0,
            })
            .collect();
        vec![MachineWorld {
            name: None,
            display: "here".into(),
            info: None,
            spaces: vec![Space {
                id: "s".into(),
                label: "s".into(),
                named: false,
                folder: String::new(),
                tabs: vec![Tab {
                    id: "t".into(),
                    label: "1".into(),
                    named: false,
                    panes,
                }],
            }],
        }]
    }

    #[test]
    fn a_finished_turn_out_of_sight_is_marked() {
        let mut unseen = Unseen::new();
        let a = world(&[("t1", "claude", AgentStatus::Working)]);
        assert!(!unseen.update(&a, None));
        let b = world(&[("t1", "claude", AgentStatus::Done)]);
        assert!(unseen.update(&b, None));
        assert!(unseen.is_unseen("t1"));
        // The same picture again changes nothing.
        assert!(!unseen.update(&b, None));
        // Choosing it clears the mark.
        assert!(unseen.see("t1"));
        assert!(!unseen.is_unseen("t1"));
    }

    #[test]
    fn the_chosen_pane_is_never_marked() {
        let mut unseen = Unseen::new();
        unseen.update(
            &world(&[("t1", "claude", AgentStatus::Working)]),
            Some("t1"),
        );
        unseen.update(&world(&[("t1", "claude", AgentStatus::Done)]), Some("t1"));
        assert!(!unseen.is_unseen("t1"));
        // A pane that was marked and is then chosen loses the mark on the next update.
        let mut other = Unseen::new();
        other.update(&world(&[("t1", "pi", AgentStatus::Working)]), None);
        other.update(&world(&[("t1", "pi", AgentStatus::Idle)]), None);
        assert!(other.is_unseen("t1"));
        assert!(other.update(&world(&[("t1", "pi", AgentStatus::Idle)]), Some("t1")));
        assert!(!other.is_unseen("t1"));
    }

    #[test]
    fn a_new_turn_clears_the_mark() {
        let mut unseen = Unseen::new();
        unseen.update(&world(&[("t1", "claude", AgentStatus::Working)]), None);
        unseen.update(&world(&[("t1", "claude", AgentStatus::Done)]), None);
        assert!(unseen.is_unseen("t1"));
        unseen.update(&world(&[("t1", "claude", AgentStatus::Working)]), None);
        assert!(!unseen.is_unseen("t1"));
        // A question after work is not a finished turn either.
        unseen.update(&world(&[("t1", "claude", AgentStatus::Blocked)]), None);
        unseen.update(&world(&[("t1", "claude", AgentStatus::Done)]), None);
        assert!(!unseen.is_unseen("t1"));
    }

    #[test]
    fn a_pane_that_is_gone_is_forgotten() {
        let mut unseen = Unseen::new();
        unseen.update(&world(&[("t1", "claude", AgentStatus::Working)]), None);
        unseen.update(&world(&[("t1", "claude", AgentStatus::Done)]), None);
        assert!(unseen.is_unseen("t1"));
        assert!(unseen.update(&world(&[("t2", "claude", AgentStatus::Idle)]), None));
        assert!(!unseen.is_unseen("t1"));
        // Shells are not agents and are never marked.
        unseen.update(
            &world(&[("t3", dogr_hc::world::SHELL_AGENT, AgentStatus::Working)]),
            None,
        );
        unseen.update(
            &world(&[("t3", dogr_hc::world::SHELL_AGENT, AgentStatus::Idle)]),
            None,
        );
        assert!(!unseen.is_unseen("t3"));
    }

    #[test]
    fn a_finished_turn_that_was_seen_rests_as_idle() {
        let mut unseen = Unseen::new();
        let done = world(&[("t1", "claude", AgentStatus::Done)]);
        let pane = &done[0].spaces[0].tabs[0].panes[0];
        // Never marked: it is drawn as idle.
        assert_eq!(unseen.shown_status(pane), AgentStatus::Idle);
        unseen.update(&world(&[("t1", "claude", AgentStatus::Working)]), None);
        unseen.update(&done, None);
        assert_eq!(unseen.shown_status(pane), AgentStatus::Done);
    }

    #[test]
    fn levels_follow_the_marks() {
        let mut unseen = Unseen::new();
        unseen.update(
            &world(&[
                ("t1", "claude", AgentStatus::Working),
                ("t2", "pi", AgentStatus::Working),
                ("t3", "codex", AgentStatus::Blocked),
                ("t4", dogr_hc::world::SHELL_AGENT, AgentStatus::Unknown),
            ]),
            None,
        );
        let now = world(&[
            ("t1", "claude", AgentStatus::Done),
            ("t2", "pi", AgentStatus::Working),
            ("t3", "codex", AgentStatus::Blocked),
            ("t4", dogr_hc::world::SHELL_AGENT, AgentStatus::Unknown),
        ]);
        unseen.update(&now, None);
        let panes = &now[0].spaces[0].tabs[0].panes;
        let levels: Vec<Option<Level>> = panes.iter().map(|p| unseen.level(p)).collect();
        assert_eq!(
            levels,
            vec![
                Some(Level::Ready),
                Some(Level::Working),
                Some(Level::Needs),
                None
            ]
        );
    }
}
