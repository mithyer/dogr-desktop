//! "Done but not yet looked at": which agents finished a turn while nobody was looking at them.
//!
//! The iOS app gets this from the bridge (a pane that was active after the person last saw it). The desktop has no such
//! clock, so every window keeps its own marks in memory: an agent that goes from working to done or idle while it is not
//! the pane on the screen stays marked until it is chosen once, or until it starts working again. The marks do not
//! survive a restart.
//!
//! What a window showed is shared with the other windows of the same core through the `dogr-seen` document of each
//! machine (`seen_share.rs`): a record says "somebody showed this terminal when its status had this `status_ms`". A mark
//! of a finish that is not newer than a record goes away, so looking at an agent on one computer clears the green dot on
//! the other; and a window that starts later marks the agents that finished since the record. Machines without documents
//! (Rex servers), a core that cannot be read, and terminals that report no time keep the plain per-window behaviour.

use std::collections::{BTreeMap, HashMap, HashSet};

use dogr_hc::facts::{AgentStatus, SHELL_AGENT};
use dogr_shell::{Machine, Pane, ScopedMachineId};

use crate::agent_dots::Level;
use crate::identity::{machine_key, pane_key_in};
use crate::seen_share::{Job, Shared};
use crate::world_view::{MachineView, PaneView};

/// What the last update saw of a pane.
#[derive(Debug)]
struct Last {
    /// Its status then, to see a change.
    status: AgentStatus,
    /// The core's time of that status (0 when the core gave none).
    since: u64,
    /// The machine and the terminal address its record goes under; `None` when the pane takes no part in the sharing (no
    /// document on the machine, or no time).
    target: Option<(ScopedMachineId, String)>,
}

/// A record of what this window showed that the document does not hold yet.
#[derive(Clone, Debug, PartialEq)]
struct Pending {
    /// The machine whose document gets it.
    owner: ScopedMachineId,
    /// The terminal's address on that machine.
    address: String,
    /// The `status_ms` that was shown.
    since: u64,
}

/// The marks, and what is known of every pane from the last time it was looked at, to see a change.
#[derive(Debug, Default)]
pub struct Unseen {
    /// What the last update saw of every agent pane, by pane key.
    last: HashMap<String, Last>,
    /// The panes that finished a turn out of sight, with the core's time of that finish (0 when it gave none).
    marked: HashMap<String, u64>,
    /// The newest record of each pane: the document's, or this window's own that the document may not hold yet.
    seen: HashMap<String, u64>,
    /// The machines whose document takes part (see [`Shared::owners`]).
    owners: HashSet<ScopedMachineId>,
    /// The records waiting to be written, by pane key.
    pending: HashMap<String, Pending>,
}

impl Unseen {
    /// An empty record: nothing is marked.
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes in what the shared documents say. Call it before [`Unseen::update`] with every new watch step.
    ///
    /// # Parameters
    /// - `shared`: the records and the machines that take part, from `seen_share::read`.
    // TEST:unseen[a_record_of_another_window_clears_the_mark, a_record_in_the_document_ends_the_wait_to_write_it]
    pub fn set_shared(&mut self, shared: Shared) {
        for (key, at) in shared.seen {
            // A record never goes back: this window may have shown the pane later than the document says.
            let known = self.seen.entry(key.clone()).or_default();
            *known = (*known).max(at);
            // The document holds what was to be written: nothing more to send for that pane.
            if self.pending.get(&key).is_some_and(|p| p.since <= at) {
                self.pending.remove(&key);
            }
        }
        self.owners = shared.owners;
    }

    /// Takes in a new picture of the world.
    ///
    /// A pane is marked when its program goes from working to done or idle and the pane is not the one on the screen
    /// (unless a record says somebody showed it since). A mark goes when the pane is chosen, when its program works or
    /// waits again (a new turn), when a record shows that another window looked at the finish, and when the pane is gone.
    /// Plain shells are never marked.
    ///
    /// A pane seen for the first time is marked when a record is older than its status (it finished after the last look
    /// of any window), and gets a first record when there is none, so that a window that starts later can tell.
    ///
    /// # Parameters
    /// - `machines`: every machine of the world.
    /// - `selected`: the key of the pane that is on the screen, if any.
    ///
    /// # Returns
    /// `true` when the set of marks changed (the window must be drawn again).
    // TEST:unseen[a_finished_turn_out_of_sight_is_marked, the_chosen_pane_is_never_marked, a_new_turn_clears_the_mark, a_pane_that_is_gone_is_forgotten, a_record_of_another_window_clears_the_mark, a_window_that_starts_later_marks_what_finished_since_the_record, a_first_look_leaves_a_record, a_pane_on_the_screen_leaves_a_record, a_missed_turn_does_not_hide_the_news_from_other_windows, a_machine_without_a_document_keeps_its_marks_to_itself]
    pub fn update(&mut self, machines: &[Machine], selected: Option<&str>) -> bool {
        let was = self.marked.clone();
        let mut present: HashSet<String> = HashSet::new();
        for pane in machines.iter().flat_map(|m| m.panes()) {
            let key = pane.key();
            let facts = pane.facts();
            if facts.agent == SHELL_AGENT {
                self.last.remove(&key);
                self.marked.remove(&key);
                present.insert(key);
                continue;
            }
            let since = facts.since_ms;
            let owner = &pane.id.0.machine;
            // A pane takes part in the sharing when its machine keeps the document and the core gave a time to compare.
            let target = (since > 0 && self.owners.contains(owner))
                .then(|| (owner.clone(), pane.id.0.native.clone()));
            let record = target.as_ref().and_then(|_| self.seen.get(&key).copied());
            let previous = self.last.get(&key).map(|l| l.status);
            // Whether this window puts a record of this status into the shared document.
            let mut write = false;
            if selected == Some(key.as_str()) {
                // The pane on the screen is being looked at: whatever it says is seen.
                self.marked.remove(&key);
                write = target.is_some() && record.is_none_or(|r| r < since);
            } else {
                match facts.status {
                    // A new turn, or a question: whatever was finished before is old news. The first record of such a
                    // pane is the time its work started, so the finish that follows is newer than it.
                    AgentStatus::Working | AgentStatus::Blocked => {
                        self.marked.remove(&key);
                        write = target.is_some() && record.is_none();
                    }
                    AgentStatus::Done | AgentStatus::Idle => {
                        if previous == Some(AgentStatus::Working) {
                            // The finish was seen here as it happened: news unless a window looked at it already.
                            if record.is_none_or(|r| r < since) {
                                self.marked.insert(key.clone(), since);
                            }
                        } else if target.is_some() && !self.marked.contains_key(&key) {
                            match record {
                                // Nobody has said anything about this pane yet: from now on it has a baseline.
                                None => write = true,
                                // First seen by this window, and it finished after the last look of any window. A change
                                // this window watched without a finish after work (a turn it did not see) is not marked:
                                // the windows that saw the work mark it themselves.
                                Some(r) if r < since && previous.is_none() => {
                                    self.marked.insert(key.clone(), since);
                                }
                                _ => {}
                            }
                        }
                    }
                    AgentStatus::Unknown => {}
                }
            }
            if write && let Some(target) = &target {
                self.record(&key, target, since);
            }
            self.last.insert(
                key.clone(),
                Last {
                    status: facts.status,
                    since,
                    target,
                },
            );
            present.insert(key);
        }
        // Panes that are gone take their record with them.
        self.last.retain(|a, _| present.contains(a));
        self.seen.retain(|a, _| present.contains(a));
        self.pending.retain(|a, _| present.contains(a));
        // A mark of a finish that a record covers is over: another window looked at it. A mark with no time (0) cannot be
        // compared and stays until the pane is chosen.
        let seen = &self.seen;
        self.marked.retain(|a, at| {
            present.contains(a) && (*at == 0 || seen.get(a).is_none_or(|record| record < &*at))
        });
        was != self.marked
    }

    /// The person looked at a pane (it was chosen or drawn).
    ///
    /// # Parameters
    /// - `key`: the pane's key.
    ///
    /// # Returns
    /// `true` when it was marked.
    // TEST:unseen[a_finished_turn_out_of_sight_is_marked, a_pane_on_the_screen_leaves_a_record]
    pub fn see(&mut self, key: &str) -> bool {
        let was = self.marked.remove(key).is_some();
        // What the pane said when it was shown goes into the shared record, once per status.
        let due = self.last.get(key).and_then(|last| {
            let target = last.target.as_ref()?;
            self.seen
                .get(key)
                .is_none_or(|record| *record < last.since)
                .then(|| (target.clone(), last.since))
        });
        if let Some((target, since)) = due {
            self.record(key, &target, since);
        }
        was
    }

    /// Notes that this window showed a pane with this status, to be written to the shared document.
    ///
    /// # Parameters
    /// - `key`: the pane's key.
    /// - `target`: the machine and the terminal address the record goes under.
    /// - `since`: the core's time of the status that was shown.
    fn record(&mut self, key: &str, target: &(ScopedMachineId, String), since: u64) {
        let known = self.seen.entry(key.to_owned()).or_default();
        if *known >= since {
            return;
        }
        *known = since;
        self.pending.insert(
            key.to_owned(),
            Pending {
                owner: target.0.clone(),
                address: target.1.clone(),
                since,
            },
        );
    }

    /// Whether there is a record that the shared documents do not hold yet.
    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// The writes to make, one per machine whose document can be written now.
    ///
    /// # Parameters
    /// - `machines`: every machine of the world (what terminals exist is told to the writer so that it can drop the
    ///   records of terminals that are gone).
    // TEST:unseen[a_pane_on_the_screen_leaves_a_record, a_machine_without_a_document_keeps_its_marks_to_itself]
    pub fn jobs(&self, machines: &[Machine]) -> Vec<Job> {
        let mut by_owner: BTreeMap<ScopedMachineId, BTreeMap<String, u64>> = BTreeMap::new();
        for pending in self.pending.values() {
            if self.owners.contains(&pending.owner) {
                by_owner
                    .entry(pending.owner.clone())
                    .or_default()
                    .insert(pending.address.clone(), pending.since);
            }
        }
        by_owner
            .into_iter()
            .map(|(owner, entries)| {
                let alive = machines
                    .iter()
                    .filter(|machine| machine.id == owner)
                    .flat_map(|machine| machine.panes())
                    .map(|pane| pane.id.0.native.clone())
                    .collect();
                Job {
                    owner,
                    entries,
                    alive,
                }
            })
            .collect()
    }

    /// A write was made: its records no longer wait (unless a newer one was noted while it ran).
    ///
    /// # Parameters
    /// - `job`: the write that was made.
    // TEST:unseen[a_record_in_the_document_ends_the_wait_to_write_it]
    pub fn acknowledge(&mut self, job: &Job) {
        let machine = machine_key(&job.owner);
        for (address, since) in &job.entries {
            let key = pane_key_in(&machine, address);
            if self.pending.get(&key).is_some_and(|p| p.since <= *since) {
                self.pending.remove(&key);
            }
        }
    }

    /// Whether a pane finished a turn the person has not seen.
    ///
    /// # Parameters
    /// - `key`: the pane's key.
    pub fn is_unseen(&self, key: &str) -> bool {
        self.marked.contains_key(key)
    }

    /// The status a pane is drawn with: a finished turn that was seen rests as idle, as in the iOS app.
    ///
    /// # Parameters
    /// - `pane`: the pane.
    // TEST:unseen[a_finished_turn_that_was_seen_rests_as_idle]
    pub fn shown_status(&self, pane: &Pane) -> AgentStatus {
        let facts = pane.facts();
        if facts.agent != SHELL_AGENT
            && facts.status == AgentStatus::Done
            && !self.is_unseen(&pane.key())
        {
            AgentStatus::Idle
        } else {
            facts.status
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
        let facts = pane.facts();
        if facts.agent == SHELL_AGENT {
            return None;
        }
        Some(match facts.status {
            AgentStatus::Blocked => Level::Needs,
            AgentStatus::Working => Level::Working,
            AgentStatus::Done | AgentStatus::Idle if self.is_unseen(&pane.key()) => Level::Ready,
            _ => Level::Recent,
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::testing as t;
    use dogr_hc::facts::{AgentStatus, SHELL_AGENT};
    use dogr_shell::Machine;
    use std::collections::HashSet;

    use super::{Level, Unseen};
    use crate::seen_share::Shared;

    /// The key of a pane of these tests by its address.
    fn k(address: &str) -> String {
        t::pane_key("this", address)
    }

    /// One machine with one pane per given (address, agent, status).
    fn world(panes: &[(&str, &'static str, AgentStatus)]) -> Vec<Machine> {
        let panes = panes
            .iter()
            .map(|(address, agent, status)| t::pane("this", address, agent, *status, ""))
            .collect();
        vec![t::machine(
            "this",
            vec![t::space("s", "", vec![t::tab("t", panes)])],
        )]
    }

    #[test]
    fn a_finished_turn_out_of_sight_is_marked() {
        let mut unseen = Unseen::new();
        let a = world(&[("t1", "claude", AgentStatus::Working)]);
        assert!(!unseen.update(&a, None));
        let b = world(&[("t1", "claude", AgentStatus::Done)]);
        assert!(unseen.update(&b, None));
        assert!(unseen.is_unseen(&k("t1")));
        // The same picture again changes nothing.
        assert!(!unseen.update(&b, None));
        // Choosing it clears the mark.
        assert!(unseen.see(&k("t1")));
        assert!(!unseen.is_unseen(&k("t1")));
    }

    #[test]
    fn the_chosen_pane_is_never_marked() {
        let mut unseen = Unseen::new();
        unseen.update(
            &world(&[("t1", "claude", AgentStatus::Working)]),
            Some(&k("t1")),
        );
        unseen.update(
            &world(&[("t1", "claude", AgentStatus::Done)]),
            Some(&k("t1")),
        );
        assert!(!unseen.is_unseen(&k("t1")));
        // A pane that was marked and is then chosen loses the mark on the next update.
        let mut other = Unseen::new();
        other.update(&world(&[("t1", "pi", AgentStatus::Working)]), None);
        other.update(&world(&[("t1", "pi", AgentStatus::Idle)]), None);
        assert!(other.is_unseen(&k("t1")));
        assert!(other.update(&world(&[("t1", "pi", AgentStatus::Idle)]), Some(&k("t1"))));
        assert!(!other.is_unseen(&k("t1")));
    }

    #[test]
    fn a_new_turn_clears_the_mark() {
        let mut unseen = Unseen::new();
        unseen.update(&world(&[("t1", "claude", AgentStatus::Working)]), None);
        unseen.update(&world(&[("t1", "claude", AgentStatus::Done)]), None);
        assert!(unseen.is_unseen(&k("t1")));
        unseen.update(&world(&[("t1", "claude", AgentStatus::Working)]), None);
        assert!(!unseen.is_unseen(&k("t1")));
        // A question after work is not a finished turn either.
        unseen.update(&world(&[("t1", "claude", AgentStatus::Blocked)]), None);
        unseen.update(&world(&[("t1", "claude", AgentStatus::Done)]), None);
        assert!(!unseen.is_unseen(&k("t1")));
    }

    #[test]
    fn a_pane_that_is_gone_is_forgotten() {
        let mut unseen = Unseen::new();
        unseen.update(&world(&[("t1", "claude", AgentStatus::Working)]), None);
        unseen.update(&world(&[("t1", "claude", AgentStatus::Done)]), None);
        assert!(unseen.is_unseen(&k("t1")));
        assert!(unseen.update(&world(&[("t2", "claude", AgentStatus::Idle)]), None));
        assert!(!unseen.is_unseen(&k("t1")));
        // Shells are not agents and are never marked.
        unseen.update(&world(&[("t3", SHELL_AGENT, AgentStatus::Working)]), None);
        unseen.update(&world(&[("t3", SHELL_AGENT, AgentStatus::Idle)]), None);
        assert!(!unseen.is_unseen(&k("t3")));
    }

    #[test]
    fn a_finished_turn_that_was_seen_rests_as_idle() {
        let mut unseen = Unseen::new();
        let done = world(&[("t1", "claude", AgentStatus::Done)]);
        let pane = &done[0].workspaces[0].tabs[0].panes[0];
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
                ("t4", SHELL_AGENT, AgentStatus::Unknown),
            ]),
            None,
        );
        let now = world(&[
            ("t1", "claude", AgentStatus::Done),
            ("t2", "pi", AgentStatus::Working),
            ("t3", "codex", AgentStatus::Blocked),
            ("t4", SHELL_AGENT, AgentStatus::Unknown),
        ]);
        unseen.update(&now, None);
        let panes = &now[0].workspaces[0].tabs[0].panes;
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

    /// One machine with one pane per given (address, agent, status, the core's time of that status).
    fn world_at(panes: &[(&str, &'static str, AgentStatus, u64)]) -> Vec<Machine> {
        let panes = panes
            .iter()
            .map(|(address, agent, status, since)| {
                let mut pane = t::pane("this", address, agent, *status, "");
                pane.activity.since = Some(*since);
                pane
            })
            .collect();
        vec![t::machine(
            "this",
            vec![t::space("s", "", vec![t::tab("t", panes)])],
        )]
    }

    /// What the documents say: the machine "this" takes part and holds these records (address, time).
    fn shared(records: &[(&str, u64)]) -> Shared {
        Shared {
            seen: records
                .iter()
                .map(|(address, since)| (k(address), *since))
                .collect(),
            owners: HashSet::from([t::machine_id("this")]),
        }
    }

    /// The records a window would write now, by address.
    fn pending(unseen: &Unseen, machines: &[Machine]) -> Vec<(String, u64)> {
        unseen
            .jobs(machines)
            .into_iter()
            .flat_map(|job| job.entries)
            .collect()
    }

    #[test]
    fn a_record_of_another_window_clears_the_mark() {
        let mut unseen = Unseen::new();
        unseen.set_shared(shared(&[]));
        unseen.update(
            &world_at(&[("t1", "claude", AgentStatus::Working, 100)]),
            None,
        );
        let done = world_at(&[("t1", "claude", AgentStatus::Done, 200)]);
        unseen.update(&done, None);
        assert!(unseen.is_unseen(&k("t1")));
        // Another window showed the pane when it had already finished: the mark here is over.
        unseen.set_shared(shared(&[("t1", 200)]));
        assert!(unseen.update(&done, None));
        assert!(!unseen.is_unseen(&k("t1")));
        // A record of an earlier status (the work, not the finish) does not clear it.
        let mut other = Unseen::new();
        other.set_shared(shared(&[("t1", 100)]));
        other.update(
            &world_at(&[("t1", "claude", AgentStatus::Working, 100)]),
            None,
        );
        other.update(&done, None);
        assert!(other.is_unseen(&k("t1")));
        other.set_shared(shared(&[("t1", 100)]));
        assert!(!other.update(&done, None));
        assert!(other.is_unseen(&k("t1")));
    }

    #[test]
    fn a_finish_that_a_record_already_covers_is_not_marked() {
        // Another window looked at the pane within the same poll in which this window saw the work end.
        let mut unseen = Unseen::new();
        unseen.set_shared(shared(&[("t1", 100)]));
        unseen.update(
            &world_at(&[("t1", "claude", AgentStatus::Working, 100)]),
            None,
        );
        unseen.set_shared(shared(&[("t1", 200)]));
        unseen.update(&world_at(&[("t1", "claude", AgentStatus::Done, 200)]), None);
        assert!(!unseen.is_unseen(&k("t1")));
    }

    #[test]
    fn a_window_that_starts_later_marks_what_finished_since_the_record() {
        let done = world_at(&[("t1", "claude", AgentStatus::Done, 200)]);
        // Somebody last looked when the agent had been working.
        let mut unseen = Unseen::new();
        unseen.set_shared(shared(&[("t1", 100)]));
        assert!(unseen.update(&done, None));
        assert!(unseen.is_unseen(&k("t1")));
        // Somebody looked after it finished: nothing to mark.
        let mut later = Unseen::new();
        later.set_shared(shared(&[("t1", 200)]));
        assert!(!later.update(&done, None));
        // The chosen pane is looked at, whatever the record says.
        let mut chosen = Unseen::new();
        chosen.set_shared(shared(&[("t1", 100)]));
        chosen.update(&done, Some(&k("t1")));
        assert!(!chosen.is_unseen(&k("t1")));
    }

    #[test]
    fn a_first_look_leaves_a_record() {
        // Nobody has said anything about the pane: this window writes the status it found, marks nothing, and so a window
        // that starts after a finish can tell that the finish is new.
        let done = world_at(&[
            ("t1", "claude", AgentStatus::Done, 200),
            ("t2", "pi", AgentStatus::Working, 150),
        ]);
        let mut unseen = Unseen::new();
        unseen.set_shared(shared(&[]));
        unseen.update(&done, None);
        assert!(!unseen.is_unseen(&k("t1")));
        assert_eq!(
            pending(&unseen, &done),
            vec![("t1".to_string(), 200), ("t2".to_string(), 150)]
        );
        // A pane that is working and has a record is not written again until somebody looks at it.
        let mut known = Unseen::new();
        known.set_shared(shared(&[("t2", 100)]));
        known.update(&done, None);
        assert_eq!(pending(&known, &done), vec![("t1".to_string(), 200)]);
    }

    #[test]
    fn a_pane_on_the_screen_leaves_a_record() {
        let mut unseen = Unseen::new();
        unseen.set_shared(shared(&[("t1", 100)]));
        let working = world_at(&[("t1", "claude", AgentStatus::Working, 150)]);
        unseen.update(&working, Some(&k("t1")));
        assert_eq!(pending(&unseen, &working), vec![("t1".to_string(), 150)]);
        // It finishes while it is on the screen: the record follows, and nothing is marked.
        let done = world_at(&[("t1", "claude", AgentStatus::Done, 200)]);
        unseen.update(&done, Some(&k("t1")));
        assert!(!unseen.is_unseen(&k("t1")));
        assert_eq!(pending(&unseen, &done), vec![("t1".to_string(), 200)]);
        // Drawing a pane (a tab group's other panes are drawn too) leaves a record without choosing it.
        let mut drawn = Unseen::new();
        drawn.set_shared(shared(&[("t1", 100)]));
        drawn.update(&done, None);
        assert!(drawn.is_unseen(&k("t1")));
        assert!(drawn.see(&k("t1")));
        assert_eq!(pending(&drawn, &done), vec![("t1".to_string(), 200)]);
        // The same status is not recorded twice.
        for job in drawn.jobs(&done) {
            drawn.acknowledge(&job);
        }
        assert!(!drawn.has_pending());
        assert!(!drawn.see(&k("t1")));
        assert!(!drawn.has_pending());
    }

    #[test]
    fn a_record_in_the_document_ends_the_wait_to_write_it() {
        let done = world_at(&[("t1", "claude", AgentStatus::Done, 200)]);
        let mut unseen = Unseen::new();
        unseen.set_shared(shared(&[("t1", 100)]));
        unseen.update(&done, Some(&k("t1")));
        assert!(unseen.has_pending());
        // The write came back in the document (the other windows read it too).
        unseen.set_shared(shared(&[("t1", 200)]));
        assert!(!unseen.has_pending());
        // A write that was made leaves nothing pending, but a newer record made while it ran stays.
        let mut busy = Unseen::new();
        busy.set_shared(shared(&[("t1", 100)]));
        busy.update(&done, Some(&k("t1")));
        let job = busy.jobs(&done).pop().unwrap();
        let newer = world_at(&[("t1", "claude", AgentStatus::Working, 300)]);
        busy.update(&newer, Some(&k("t1")));
        busy.acknowledge(&job);
        assert_eq!(pending(&busy, &newer), vec![("t1".to_string(), 300)]);
    }

    #[test]
    fn a_missed_turn_does_not_hide_the_news_from_other_windows() {
        // This window polled between two turns and never saw the work: it marks nothing, and it writes nothing that
        // could clear the mark another window made when it did see the finish.
        let mut unseen = Unseen::new();
        unseen.set_shared(shared(&[("t1", 100)]));
        unseen.update(&world_at(&[("t1", "claude", AgentStatus::Done, 100)]), None);
        let later = world_at(&[("t1", "claude", AgentStatus::Done, 200)]);
        unseen.update(&later, None);
        assert!(!unseen.is_unseen(&k("t1")));
        assert!(pending(&unseen, &later).is_empty());
    }

    #[test]
    fn a_machine_without_a_document_keeps_its_marks_to_itself() {
        // No machine takes part: no record is kept, and the marks work as they always did.
        let mut unseen = Unseen::new();
        let working = world_at(&[("t1", "claude", AgentStatus::Working, 100)]);
        unseen.update(&working, Some(&k("t1")));
        assert!(!unseen.has_pending());
        let done = world_at(&[("t1", "claude", AgentStatus::Done, 200)]);
        unseen.update(&working, None);
        unseen.update(&done, None);
        assert!(unseen.is_unseen(&k("t1")));
        // A record of a machine that does not take part (another machine's key) changes nothing.
        unseen.set_shared(Shared {
            seen: [(k("t1"), 500)].into(),
            owners: HashSet::new(),
        });
        assert!(unseen.jobs(&done).is_empty());
        // A status without a time cannot be compared, so it is not shared either.
        let mut timeless = Unseen::new();
        timeless.set_shared(shared(&[]));
        timeless.update(&world(&[("t1", "claude", AgentStatus::Working)]), None);
        timeless.update(&world(&[("t1", "claude", AgentStatus::Done)]), None);
        assert!(timeless.is_unseen(&k("t1")));
        assert!(!timeless.has_pending());
    }

    #[test]
    fn a_gone_pane_takes_its_pending_record_with_it() {
        let done = world_at(&[("t1", "claude", AgentStatus::Done, 200)]);
        let mut unseen = Unseen::new();
        unseen.set_shared(shared(&[("t1", 100)]));
        unseen.update(&done, Some(&k("t1")));
        assert!(unseen.has_pending());
        unseen.update(&world_at(&[("t2", "pi", AgentStatus::Idle, 5)]), None);
        // Only the new pane's first record is waiting.
        assert_eq!(
            pending(&unseen, &world_at(&[("t2", "pi", AgentStatus::Idle, 5)])),
            vec![("t2".to_string(), 5)]
        );
    }
}
