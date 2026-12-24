//! "Done but not yet looked at": which agents finished a turn while nobody was looking at them.
//!
//! The iOS app gets this from the bridge (a pane that was active after the person last saw it). The desktop has no such
//! clock, so every window keeps its own marks in memory: an agent that goes from working to done or idle while it is not
//! the pane on the screen stays marked until it is chosen once, or until it starts working again. The marks do not
//! survive a restart.
//!
//! What a window showed is shared with the other windows of the same core through the `dogr-seen` document of each
//! machine (`seen_share.rs`). It holds two kinds of record, both a terminal's `status_ms`:
//!
//! - a **seen** record: "somebody showed this terminal when its status had this time". A mark of a finish that is not
//!   newer than a seen record goes away, so looking at an agent on one computer clears the green dot on the other.
//! - a **base** record: "somebody found this terminal in this status and nobody had said anything yet". It is only a
//!   floor for a window that starts later, which marks the agents that finished after it. It never clears a mark: the
//!   window that wrote it showed nothing, and the window that saw the finish live still owes the person that news.
//!
//! The core's count of ended turns goes with each record (`turns` in the document): a terminal whose status time moved
//! after the last look while its count stayed the same only changed its word, and is not news to a window that starts
//! later.
//!
//! Machines without documents (Rex servers), a core that cannot be read, and terminals that report no time keep the plain
//! per-window behaviour.
//!
//! A look is never lost: what this window showed while a machine's document could not be read waits until it can, a
//! record that waits is kept while its pane is missing from the world for a moment, and the window writes what still
//! waits when it quits (`ui/seen_area.rs`). A lost look would come back after a restart as a finish nobody looked at.
//! For the same reason the comparison of a pane with the records ("did it finish after the last look?") is made the
//! first time its machine's document can be read, not the first time the pane is seen.

use std::collections::{BTreeMap, HashMap, HashSet};

use dogr_hc::facts::{AgentStatus, SHELL_AGENT};
use dogr_shell::{Machine, Pane, ScopedMachineId};

use crate::agent_dots::Level;
use crate::identity::{machine_key, pane_key_in};
use crate::seen_share::{Job, PRUNE_AFTER_MS, Shared, TurnAt, local_address, record_key};
use crate::world_view::{MachineView, PaneView};

/// What the last update saw of a pane.
#[derive(Debug)]
struct Last {
    /// Its status then, to see a change.
    status: AgentStatus,
    /// The core's time of that status (0 when the core gave none).
    since: u64,
    /// The core's count of ended turns then, when it gives one.
    turn: Option<u64>,
    /// The machine and the terminal address its record goes under (the address on the machine's own core,
    /// [`local_address`]); `None` when the core gave no time to compare. A pane whose machine's document cannot be read now
    /// still has one: what this window shows of it waits to be written.
    target: Option<(ScopedMachineId, String)>,
    /// Whether the pane was compared once with a document that could be read (the first-look rule of
    /// [`Unseen::update`] ran for it). A comparison that the count of ended turns held open (the same count as the newest
    /// record) does not count. It starts again when the pane leaves the world and comes back.
    judged: bool,
}

/// The records of one pane that the document does not hold yet.
#[derive(Clone, Debug, PartialEq)]
struct Pending {
    /// The machine whose document gets them.
    owner: ScopedMachineId,
    /// The terminal's address on that machine's own core ([`local_address`]).
    address: String,
    /// The `status_ms` of the status that was shown, when that is waiting to be written.
    seen: Option<u64>,
    /// The `status_ms` of the status that was found first, when that is waiting to be written.
    base: Option<u64>,
    /// The count of ended turns at one of those times, when that is waiting to be written.
    turn: Option<TurnAt>,
}

impl Pending {
    /// Forgets what the document holds now: a part that is not newer than what it says no longer waits.
    ///
    /// # Parameters
    /// - `seen`: the document's `seen` time for the terminal, if it has one.
    /// - `base`: the document's `base` time for the terminal, if it has one.
    /// - `turn`: the document's count of ended turns for the terminal, if it has one.
    fn settle(&mut self, seen: Option<u64>, base: Option<u64>, turn: Option<TurnAt>) {
        if let (Some(waiting), Some(held)) = (self.seen, seen)
            && waiting <= held
        {
            self.seen = None;
        }
        if let (Some(waiting), Some(held)) = (self.base, base)
            && waiting <= held
        {
            self.base = None;
        }
        if let (Some(waiting), Some(held)) = (self.turn, turn)
            && waiting <= held
        {
            self.turn = None;
        }
    }

    /// Whether nothing is waiting any more.
    fn is_empty(&self) -> bool {
        self.seen.is_none() && self.base.is_none() && self.turn.is_none()
    }
}

/// The records of one machine that a write holds: the `seen` records, the `base` records and the counts of ended turns,
/// each by terminal address.
type Written = (
    BTreeMap<String, u64>,
    BTreeMap<String, u64>,
    BTreeMap<String, TurnAt>,
);

/// The key of the records of a pane's target ([`record_key`]).
///
/// # Parameters
/// - `target`: the machine and the terminal's address on that machine's own core.
fn record_of(target: &(ScopedMachineId, String)) -> String {
    record_key(&target.0, &target.1)
}

/// The pane the person is actively looking at now: the chosen pane when this window is in front, else `None`.
///
/// # Parameters
/// - `window_active`: whether this window is currently the frontmost active window.
/// - `selected`: the key of the pane chosen in this window, if any.
///
/// # Returns
/// `selected` when `window_active` is `true`, otherwise `None`.
// TEST:unseen[a_background_window_leaves_the_chosen_pane_marked]
pub fn looking(window_active: bool, selected: Option<&str>) -> Option<&str> {
    window_active.then_some(selected).flatten()
}

/// The marks, and what is known of every pane from the last time it was looked at, to see a change.
///
/// The marks and the memory of each pane are kept by pane key; the records by record key ([`record_key`]), which differs
/// for a pane reached through another core, so that the records match the ones the machine's own windows write.
#[derive(Debug, Default)]
pub struct Unseen {
    /// What the last update saw of every agent pane, by pane key.
    last: HashMap<String, Last>,
    /// The panes that finished a turn out of sight, with the core's time of that finish (0 when it gave none), by pane key.
    marked: HashMap<String, u64>,
    /// The newest `seen` record of each terminal, by record key: the document's, or this window's own that the document
    /// may not hold yet.
    seen: HashMap<String, u64>,
    /// The newest `base` record of each terminal, likewise.
    base: HashMap<String, u64>,
    /// The count of ended turns of each terminal at the newest time known with one, likewise.
    turns: HashMap<String, TurnAt>,
    /// The machines whose document takes part (see [`Shared::owners`]).
    owners: HashSet<ScopedMachineId>,
    /// The records waiting to be written, by record key.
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
            if let Some(pending) = self.pending.get_mut(&key) {
                pending.settle(Some(at), None, None);
            }
        }
        for (key, at) in shared.base {
            let known = self.base.entry(key.clone()).or_default();
            *known = (*known).max(at);
            if let Some(pending) = self.pending.get_mut(&key) {
                pending.settle(None, Some(at), None);
            }
        }
        for (key, at) in shared.turns {
            let known = self.turns.entry(key.clone()).or_default();
            *known = (*known).max(at);
            if let Some(pending) = self.pending.get_mut(&key) {
                pending.settle(None, None, Some(at));
            }
        }
        self.pending.retain(|_, pending| !pending.is_empty());
        self.owners = shared.owners;
    }

    /// The oldest time from which a finish of a pane counts as news to a window that did not see it happen: the newer of
    /// the pane's two records.
    ///
    /// # Parameters
    /// - `key`: the record key of the pane's terminal.
    ///
    /// # Returns
    /// `None` when nobody has said anything about the pane.
    fn floor(&self, key: &str) -> Option<u64> {
        self.seen
            .get(key)
            .copied()
            .into_iter()
            .chain(self.base.get(key).copied())
            .max()
    }

    /// Whether the newest record of a terminal was made while the terminal had ended as many turns as it has now: then a
    /// newer status time is only a new word of the program (`done` again after a helper's question, for example), not a
    /// finished turn.
    ///
    /// # Parameters
    /// - `key`: the record key of the pane's terminal.
    /// - `floor`: the time of the newest record ([`Unseen::floor`]).
    /// - `turn`: the terminal's count of ended turns now, when the core gives one.
    ///
    /// # Returns
    /// `false` when it cannot be told: no count now, no count with the records, or a count of an older time (written
    /// before an older Dogr wrote the newest record). A count that went down (a terminal address the core gave out again)
    /// is not the same either.
    fn same_turn(&self, key: &str, floor: u64, turn: Option<u64>) -> bool {
        let Some(now) = turn else {
            return false;
        };
        self.turns
            .get(key)
            .is_some_and(|(at, then)| *at == floor && *then == now)
    }

    /// Takes in a new picture of the world.
    ///
    /// A pane is marked when its program goes from working to done or idle (or when its count of ended turns rises on
    /// a known pane whose short `working` state coalesced between updates) and the pane is not being looked at on the
    /// active screen (unless a `seen` record says somebody showed it since). A mark goes when the pane is chosen, when
    /// its program works or waits again (a new turn), when a `seen` record shows that another window looked at the
    /// finish, and when the pane is gone. Plain shells are never marked. A `base` record never ends a mark: it only
    /// says that a window found the pane in that status, not that anybody looked at the finish.
    ///
    /// A pane seen for the first time is marked when it is done and its records are older than its status (it finished
    /// after the last look of any window), and gets a `base` record when it has none, so that a window that starts later
    /// can tell. An `idle` pane is not marked then: only a finish this window watched counts for it. Nor is a pane whose
    /// count of ended turns is the one the newest record was made with ([`Unseen::same_turn`]).
    ///
    /// # Parameters
    /// - `machines`: every machine of the world.
    /// - `selected`: the key of the pane that is on the active screen, if any (see [`looking`]).
    ///
    /// # Returns
    /// `true` when the set of marks changed (the window must be drawn again).
    // TEST:unseen[a_finished_turn_out_of_sight_is_marked, the_chosen_pane_is_never_marked, a_new_turn_clears_the_mark, a_pane_that_is_gone_is_forgotten, a_record_of_another_window_clears_the_mark, a_window_that_starts_later_marks_what_finished_since_the_record, a_first_look_leaves_a_record, a_pane_on_the_screen_leaves_a_record, a_missed_turn_does_not_hide_the_news_from_other_windows, a_machine_without_a_document_keeps_its_marks_to_itself, a_pane_that_blinks_out_keeps_its_pending_record, a_look_while_the_document_cannot_be_read_waits_for_it, the_first_look_waits_for_a_document_that_can_be_read, a_window_that_starts_later_does_not_mark_an_idle_agent, a_new_word_without_a_new_turn_is_not_news, a_look_writes_the_count_of_turns, a_coalesced_turn_marks_by_its_turn_count, a_background_window_leaves_the_chosen_pane_marked]
    pub fn update(&mut self, machines: &[Machine], selected: Option<&str>) -> bool {
        let was = self.marked.clone();
        let mut present: HashSet<String> = HashSet::new();
        // The record keys of the panes that are there (they differ from the pane keys for a machine reached through another
        // core).
        let mut present_records: HashSet<String> = HashSet::new();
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
            // A pane with a time to compare has a place for its records; whether its machine's document can be read now
            // decides only what may be concluded from the records (a look is noted either way and waits to be written).
            // The records go under the address the machine's own core gives the terminal, so that a window on that
            // machine and one that reaches it through another core read and write the same record.
            let target =
                (since > 0).then(|| (owner.clone(), local_address(&pane.id.0.native).to_owned()));
            let record = target.as_ref().map(record_of);
            let readable = target.is_some() && self.owners.contains(owner);
            // What a window showed of this pane (this window's own looks count while the document cannot be read), and
            // the floor of what is old news (the newer of both kinds of record), which needs the document.
            let shown = record.as_ref().and_then(|r| self.seen.get(r).copied());
            let floor = match &record {
                Some(r) if readable => self.floor(r),
                _ => None,
            };
            if let Some(record) = &record {
                present_records.insert(record.clone());
            }
            let previous = self.last.get(&key).map(|l| l.status);
            let last_turn = self.last.get(&key).and_then(|l| l.turn);
            // The core increments `turn` only when leaving `working`, so a higher count on a known pane proves a
            // turn ended even when a short `working` state coalesced between updates.
            let turn_ended = matches!((last_turn, facts.turn), (Some(was), Some(now)) if now > was);
            let judged = self.last.get(&key).is_some_and(|l| l.judged);
            // A `done` pane whose status time is newer than the newest record while its count of ended turns is the one
            // that record was made with: the program only changed its word since, or the core has sent the new time and
            // not yet the new count (it sends the two one after the other). Such a pane is not marked and stays open to
            // comparison, so that a count that follows a moment later still makes the finish news.
            let same_turn = facts.status == AgentStatus::Done
                && match (&record, floor) {
                    (Some(key), Some(r)) => r < since && self.same_turn(key, r, facts.turn),
                    _ => false,
                };
            if selected == Some(key.as_str()) {
                // The pane on the screen is being looked at: whatever it says is seen.
                self.marked.remove(&key);
                // The same time again is noted as well: its count of ended turns may have come after it.
                if let Some(target) = &target
                    && shown.is_none_or(|r| r <= since)
                {
                    self.record_seen(target, since, facts.turn);
                }
            } else {
                match facts.status {
                    // A new turn, or a question: whatever was finished before is old news. The first record of such a
                    // pane is the time its work started, so the finish that follows is newer than it.
                    AgentStatus::Working | AgentStatus::Blocked => {
                        self.marked.remove(&key);
                        // A baseline says "nobody had said anything": only a document that could be read can tell.
                        if let Some(target) = &target
                            && readable
                            && floor.is_none()
                        {
                            self.record_base(target, since, facts.turn);
                        }
                    }
                    AgentStatus::Done | AgentStatus::Idle => {
                        if previous == Some(AgentStatus::Working) || turn_ended {
                            // The finish was seen here as it happened (or proved by the core's turn count when a
                            // short working phase coalesced between updates): news unless a window showed it
                            // already. A `base` record of the same time does not count: it was written by a window
                            // that showed nothing.
                            if shown.is_none_or(|r| r < since) {
                                self.marked.insert(key.clone(), since);
                            }
                        } else if let Some(target) = &target
                            && readable
                            && !self.marked.contains_key(&key)
                        {
                            match floor {
                                // Nobody has said anything about this pane yet: from now on it has a baseline. It is a
                                // `base` record because this window showed nothing: a mark that another window holds
                                // for this very finish must stay.
                                None => self.record_base(target, since, facts.turn),
                                // First compared with the document by this window, and it finished after the last look
                                // of any window. A change this window watched without a finish after work (a turn it
                                // did not see) is not marked: the windows that saw the work mark it themselves. Only a
                                // `done` counts here: a program also reports `idle` without having worked (pi does
                                // when a session is switched or reset), and without having watched the work this window
                                // cannot tell the two apart. Nor does a newer time at the count of ended turns the
                                // newest record was made with (`same_turn` above).
                                Some(r)
                                    if r < since
                                        && !judged
                                        && facts.status == AgentStatus::Done
                                        && !same_turn =>
                                {
                                    self.marked.insert(key.clone(), since);
                                }
                                _ => {}
                            }
                        }
                    }
                    AgentStatus::Unknown => {}
                }
            }
            self.last.insert(
                key.clone(),
                Last {
                    status: facts.status,
                    since,
                    turn: facts.turn,
                    target,
                    // A comparison held open by the count of turns has not been made yet.
                    judged: judged || (readable && !same_turn),
                },
            );
            present.insert(key);
        }
        // Panes that are gone take their memory with them, except a record that still waits to be written: a pane is also
        // missing while its machine's link is rebuilt, and a look that was dropped then would come back as a finish
        // nobody looked at. The record goes when it is written (the writer drops the records of terminals that are gone).
        // This window's own times stay with it, so that the pane is not judged against the document alone when it returns.
        let pending = &self.pending;
        self.last.retain(|a, _| present.contains(a));
        self.seen
            .retain(|r, _| present_records.contains(r) || pending.contains_key(r));
        self.base
            .retain(|r, _| present_records.contains(r) || pending.contains_key(r));
        self.turns
            .retain(|r, _| present_records.contains(r) || pending.contains_key(r));
        // A mark of a finish that a `seen` record covers is over: another window looked at it. A mark with no time (0)
        // cannot be compared and stays until the pane is chosen.
        let seen = &self.seen;
        let last = &self.last;
        self.marked.retain(|a, at| {
            let shown = last
                .get(a)
                .and_then(|l| l.target.as_ref())
                .and_then(|target| seen.get(&record_of(target)));
            present.contains(a) && (*at == 0 || shown.is_none_or(|record| record < &*at))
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
                .get(&record_of(target))
                .is_none_or(|record| *record <= last.since)
                .then(|| (target.clone(), last.since, last.turn))
        });
        if let Some((target, since, turn)) = due {
            self.record_seen(&target, since, turn);
        }
        was
    }

    /// Notes that this window showed a pane with this status, to be written to the shared document as a `seen` record.
    ///
    /// # Parameters
    /// - `target`: the machine and the terminal address the record goes under.
    /// - `since`: the core's time of the status that was shown.
    /// - `turn`: the core's count of ended turns then, when it gives one; it is written with the time.
    // TEST:unseen[a_pane_on_the_screen_leaves_a_record, a_look_writes_the_count_of_turns]
    fn record_seen(&mut self, target: &(ScopedMachineId, String), since: u64, turn: Option<u64>) {
        let known = self.seen.entry(record_of(target)).or_default();
        if *known >= since {
            // The time is recorded already; the count may have come after it (the core sends the new time first), and
            // then it still has to be written with that time.
            if *known == since {
                self.record_turn(target, since, turn);
            }
            return;
        }
        *known = since;
        self.pending_of(target).seen = Some(since);
        self.record_turn(target, since, turn);
    }

    /// Notes that this window found a pane in this status when nobody had said anything about it, to be written to the
    /// shared document as a `base` record. Unlike [`Unseen::record_seen`] it never ends a mark, here or in another window.
    ///
    /// # Parameters
    /// - `target`: the machine and the terminal address the record goes under.
    /// - `since`: the core's time of the status that was found.
    /// - `turn`: the core's count of ended turns then, when it gives one; it is written with the time.
    // TEST:unseen[a_first_look_leaves_a_record, a_baseline_of_another_window_does_not_clear_a_mark, a_look_writes_the_count_of_turns]
    fn record_base(&mut self, target: &(ScopedMachineId, String), since: u64, turn: Option<u64>) {
        let known = self.base.entry(record_of(target)).or_default();
        if *known >= since {
            return;
        }
        *known = since;
        self.pending_of(target).base = Some(since);
        self.record_turn(target, since, turn);
    }

    /// Notes the count of ended turns a terminal had at a status time this window records, to be written with it.
    ///
    /// # Parameters
    /// - `target`: the machine and the terminal address the count goes under.
    /// - `since`: the time of the record it belongs to.
    /// - `turn`: the count, when the core gives one; nothing is noted without it.
    // TEST:unseen[a_look_writes_the_count_of_turns]
    fn record_turn(&mut self, target: &(ScopedMachineId, String), since: u64, turn: Option<u64>) {
        let Some(turn) = turn else {
            return;
        };
        let known = self.turns.entry(record_of(target)).or_default();
        if *known >= (since, turn) {
            return;
        }
        *known = (since, turn);
        self.pending_of(target).turn = Some((since, turn));
    }

    /// The waiting records of a terminal, made empty when there are none yet.
    ///
    /// # Parameters
    /// - `target`: the machine and the terminal address the records go under.
    fn pending_of(&mut self, target: &(ScopedMachineId, String)) -> &mut Pending {
        self.pending
            .entry(record_of(target))
            .or_insert_with(|| Pending {
                owner: target.0.clone(),
                address: target.1.clone(),
                seen: None,
                base: None,
                turn: None,
            })
    }

    /// Whether there is a record that the shared documents do not hold yet and that can be written now (its machine's
    /// document can be read). Records of a machine whose document cannot be read wait without asking for a write.
    // TEST:unseen[a_pane_on_the_screen_leaves_a_record, a_record_in_the_document_ends_the_wait_to_write_it, a_look_while_the_document_cannot_be_read_waits_for_it]
    pub fn has_pending(&self) -> bool {
        self.pending
            .values()
            .any(|pending| self.owners.contains(&pending.owner))
    }

    /// The writes to make, one per machine whose document can be written now.
    ///
    /// # Parameters
    /// - `machines`: every machine of the world (what terminals exist is told to the writer so that it can drop the
    ///   records of terminals that are gone, see [`Job::merged`]).
    /// - `now_ms`: the time now in unix milliseconds, from which the writer's cut for dropping old records is made.
    ///
    /// # Returns
    /// One job for each machine that has records waiting and takes part.
    // TEST:unseen[a_pane_on_the_screen_leaves_a_record, a_machine_without_a_document_keeps_its_marks_to_itself, a_job_names_the_terminals_that_exist_and_the_cut_for_old_records]
    pub fn jobs(&self, machines: &[Machine], now_ms: u64) -> Vec<Job> {
        let mut by_owner: BTreeMap<ScopedMachineId, Written> = BTreeMap::new();
        for pending in self.pending.values() {
            if self.owners.contains(&pending.owner) {
                let (seen, base, turns) = by_owner.entry(pending.owner.clone()).or_default();
                if let Some(at) = pending.seen {
                    seen.insert(pending.address.clone(), at);
                }
                if let Some(at) = pending.base {
                    base.insert(pending.address.clone(), at);
                }
                if let Some(at) = pending.turn {
                    turns.insert(pending.address.clone(), at);
                }
            }
        }
        by_owner
            .into_iter()
            .map(|(owner, (seen, base, turns))| {
                let alive = machines
                    .iter()
                    .filter(|machine| machine.id == owner)
                    .flat_map(|machine| machine.panes())
                    .map(|pane| local_address(&pane.id.0.native).to_owned())
                    .collect();
                Job {
                    owner,
                    seen,
                    base,
                    turns,
                    alive,
                    prune_before: now_ms.saturating_sub(PRUNE_AFTER_MS),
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
        for address in job
            .seen
            .keys()
            .chain(job.base.keys())
            .chain(job.turns.keys())
        {
            let key = pane_key_in(&machine, address);
            if let Some(pending) = self.pending.get_mut(&key) {
                pending.settle(
                    job.seen.get(address).copied(),
                    job.base.get(address).copied(),
                    job.turns.get(address).copied(),
                );
            }
        }
        self.pending.retain(|_, pending| !pending.is_empty());
    }

    /// Whether a pane finished a turn the person has not seen.
    ///
    /// # Parameters
    /// - `key`: the pane's key.
    pub fn is_unseen(&self, key: &str) -> bool {
        self.marked.contains_key(key)
    }

    /// The status a pane is drawn with: an unseen finish (whether the program ended on `done` or `idle`) draws as
    /// `Done`, while a finished turn that was seen rests as `Idle`, as in the iOS app.
    ///
    /// # Parameters
    /// - `pane`: the pane.
    ///
    /// # Returns
    /// The status to colour and animate the pane's dot with.
    // TEST:unseen[a_finished_turn_that_was_seen_rests_as_idle, an_unseen_idle_finish_draws_as_done]
    pub fn shown_status(&self, pane: &Pane) -> AgentStatus {
        let facts = pane.facts();
        if facts.agent == SHELL_AGENT {
            return facts.status;
        }
        match facts.status {
            AgentStatus::Done | AgentStatus::Idle if self.is_unseen(&pane.key()) => {
                AgentStatus::Done
            }
            AgentStatus::Done => AgentStatus::Idle,
            other => other,
        }
    }

    /// The dot of every agent pane, whether a row of it is on the screen or not (see
    /// [`crate::status_dot::note_status_dot`]). Panes of a plain shell have no dot and are left out.
    ///
    /// # Parameters
    /// - `machines`: every machine of the world.
    ///
    /// # Returns
    /// For each agent pane its key, the status to draw it with (see [`Self::shown_status`]) and whether it failed.
    // TEST:unseen[every_agent_pane_has_a_dot_with_the_status_it_is_drawn_with]
    pub fn agent_dots<'a>(
        &'a self,
        machines: &'a [Machine],
    ) -> impl Iterator<Item = (String, AgentStatus, bool)> + 'a {
        machines.iter().flat_map(|m| m.panes()).filter_map(|pane| {
            let facts = pane.facts();
            (facts.agent != SHELL_AGENT)
                .then(|| (pane.key(), self.shown_status(pane), facts.failed))
        })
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

    use super::{Level, Unseen, looking};
    use crate::seen_share::{PRUNE_AFTER_MS, Shared, record_key};

    /// The key of a pane of these tests by its address.
    fn k(address: &str) -> String {
        t::pane_key("this", address)
    }

    #[test]
    fn every_agent_pane_has_a_dot_with_the_status_it_is_drawn_with() {
        let mut unseen = Unseen::default();
        let working = world(&[
            ("t1", "claude", AgentStatus::Working),
            ("t2", SHELL_AGENT, AgentStatus::Idle),
        ]);
        unseen.update(&working, None);
        let done = world(&[
            ("t1", "claude", AgentStatus::Done),
            ("t2", SHELL_AGENT, AgentStatus::Idle),
        ]);
        unseen.update(&done, None);
        // Finished out of sight: blue (done); the shell has no dot.
        let dots: Vec<_> = unseen.agent_dots(&done).collect();
        assert_eq!(dots, vec![(k("t1"), AgentStatus::Done, false)]);
        unseen.see(&k("t1"));
        let dots: Vec<_> = unseen.agent_dots(&done).collect();
        assert_eq!(dots, vec![(k("t1"), AgentStatus::Idle, false)]);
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

    /// What the documents say: the machine "this" takes part and holds these `seen` records (address, time).
    fn shared(records: &[(&str, u64)]) -> Shared {
        shared_with_base(records, &[])
    }

    /// Like [`shared`], with `base` records as well.
    fn shared_with_base(seen: &[(&str, u64)], base: &[(&str, u64)]) -> Shared {
        let keyed = |records: &[(&str, u64)]| {
            records
                .iter()
                .map(|(address, since)| (k(address), *since))
                .collect()
        };
        Shared {
            seen: keyed(seen),
            base: keyed(base),
            turns: Default::default(),
            owners: HashSet::from([t::machine_id("this")]),
        }
    }

    /// The `seen` records a window would write now, by address.
    fn pending(unseen: &Unseen, machines: &[Machine]) -> Vec<(String, u64)> {
        unseen
            .jobs(machines, 0)
            .into_iter()
            .flat_map(|job| job.seen)
            .collect()
    }

    /// The `base` records a window would write now, by address.
    fn pending_base(unseen: &Unseen, machines: &[Machine]) -> Vec<(String, u64)> {
        unseen
            .jobs(machines, 0)
            .into_iter()
            .flat_map(|job| job.base)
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
    fn a_window_that_starts_later_does_not_mark_an_idle_agent() {
        // The agent went idle after the last look, which is also what a switched or reset session reports.
        let idle = world_at(&[("t1", "pi", AgentStatus::Idle, 200)]);
        let mut unseen = Unseen::new();
        unseen.set_shared(shared(&[("t1", 100)]));
        assert!(!unseen.update(&idle, None));
        assert!(!unseen.is_unseen(&k("t1")));
        // Nor later, when it was compared once already.
        assert!(!unseen.update(&idle, None));
        // A `done` after the last look is news, as before.
        let mut done = Unseen::new();
        done.set_shared(shared(&[("t1", 100)]));
        assert!(done.update(&world_at(&[("t1", "pi", AgentStatus::Done, 200)]), None));
        // A window that watched the work end in `idle` still marks it.
        let mut live = Unseen::new();
        live.set_shared(shared(&[("t1", 100)]));
        live.update(&world_at(&[("t1", "pi", AgentStatus::Working, 150)]), None);
        assert!(live.update(&idle, None));
        assert!(live.is_unseen(&k("t1")));
    }

    /// Like [`world_at`], with the core's count of ended turns of each pane (address, agent, status, time, count).
    fn world_turn(panes: &[(&str, &'static str, AgentStatus, u64, u64)]) -> Vec<Machine> {
        let panes = panes
            .iter()
            .map(|(address, agent, status, since, turn)| {
                let mut pane = t::pane("this", address, agent, *status, "");
                pane.activity.since = Some(*since);
                pane.activity.turn = Some(*turn);
                pane
            })
            .collect();
        vec![t::machine(
            "this",
            vec![t::space("s", "", vec![t::tab("t", panes)])],
        )]
    }

    /// Like [`shared`], with the count of ended turns that goes with each `seen` record (address, time, count).
    fn shared_turns(records: &[(&str, u64, u64)]) -> Shared {
        let times: Vec<(&str, u64)> = records.iter().map(|(a, at, _)| (*a, *at)).collect();
        let mut shared = shared(&times);
        shared.turns = records
            .iter()
            .map(|(address, at, turn)| (k(address), (*at, *turn)))
            .collect();
        shared
    }

    #[test]
    fn a_new_word_without_a_new_turn_is_not_news() {
        // Somebody looked at the finish of the third turn; since then the agent's word changed (a helper asked and was
        // answered) without a new turn.
        let mut unseen = Unseen::new();
        unseen.set_shared(shared_turns(&[("t1", 100, 3)]));
        let same = world_turn(&[("t1", "claude", AgentStatus::Done, 200, 3)]);
        assert!(!unseen.update(&same, None));
        assert!(!unseen.is_unseen(&k("t1")));
        // A fourth turn that ended after the look is news.
        let mut later = Unseen::new();
        later.set_shared(shared_turns(&[("t1", 100, 3)]));
        assert!(later.update(
            &world_turn(&[("t1", "claude", AgentStatus::Done, 200, 4)]),
            None
        ));
        // A count of an older time (an older Dogr wrote the newest record, without a count) is not used.
        let mut older = Unseen::new();
        let mut records = shared_turns(&[("t1", 100, 3)]);
        records.seen.insert(k("t1"), 150);
        older.set_shared(records);
        assert!(older.update(&same, None));
        // Nor a count that went down: the core gave the address out again.
        let mut reused = Unseen::new();
        reused.set_shared(shared_turns(&[("t1", 100, 3)]));
        assert!(reused.update(
            &world_turn(&[("t1", "claude", AgentStatus::Done, 200, 1)]),
            None
        ));
        // The core sends the new count a moment after the new time: the finish is news once it arrives.
        assert!(unseen.update(
            &world_turn(&[("t1", "claude", AgentStatus::Done, 200, 4)]),
            None
        ));
        assert!(unseen.is_unseen(&k("t1")));
        // A core that gives no count keeps the rule of the times.
        let mut bare = Unseen::new();
        bare.set_shared(shared_turns(&[("t1", 100, 3)]));
        assert!(bare.update(&world_at(&[("t1", "claude", AgentStatus::Done, 200)]), None));
    }

    #[test]
    fn a_look_writes_the_count_of_turns() {
        let done = world_turn(&[("t1", "claude", AgentStatus::Done, 200, 4)]);
        let mut unseen = Unseen::new();
        unseen.set_shared(shared_turns(&[("t1", 100, 3)]));
        unseen.update(&done, Some(&k("t1")));
        let job = unseen.jobs(&done, 0).pop().unwrap();
        assert_eq!(job.seen.get("t1"), Some(&200));
        assert_eq!(job.turns.get("t1"), Some(&(200, 4)));
        // The write ends the wait for both.
        unseen.acknowledge(&job);
        assert!(!unseen.has_pending());
        // A first look writes its count with the baseline.
        let mut first = Unseen::new();
        first.set_shared(shared(&[]));
        first.update(&done, None);
        let job = first.jobs(&done, 0).pop().unwrap();
        assert_eq!(
            (job.base.get("t1"), job.turns.get("t1")),
            (Some(&200), Some(&(200, 4)))
        );
        // A document that already holds the count ends its wait as well.
        first.set_shared(shared_turns(&[("t1", 200, 4)]));
        let job = first.jobs(&done, 0).pop().unwrap();
        assert!(job.turns.is_empty());
        // A count that comes after its time is still written with it.
        let mut late = Unseen::new();
        late.set_shared(shared_turns(&[("t1", 100, 3)]));
        late.update(
            &world_turn(&[("t1", "claude", AgentStatus::Done, 200, 3)]),
            Some(&k("t1")),
        );
        late.acknowledge(&late.jobs(&done, 0).pop().unwrap());
        late.update(&done, Some(&k("t1")));
        assert_eq!(
            late.jobs(&done, 0).pop().unwrap().turns.get("t1"),
            Some(&(200, 4))
        );
        // Without a count nothing more is written.
        let mut bare = Unseen::new();
        bare.set_shared(shared(&[]));
        let plain = world_at(&[("t1", "claude", AgentStatus::Done, 200)]);
        bare.update(&plain, Some(&k("t1")));
        assert!(bare.jobs(&plain, 0).pop().unwrap().turns.is_empty());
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
        // What it found is a baseline, not a look: it is written as `base` and nothing as `seen`.
        assert_eq!(
            pending_base(&unseen, &done),
            vec![("t1".to_string(), 200), ("t2".to_string(), 150)]
        );
        assert!(pending(&unseen, &done).is_empty());
        // A pane that is working and has a record is not written again until somebody looks at it.
        let mut known = Unseen::new();
        known.set_shared(shared(&[("t2", 100)]));
        known.update(&done, None);
        assert_eq!(pending_base(&known, &done), vec![("t1".to_string(), 200)]);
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
        for job in drawn.jobs(&done, 0) {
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
        let job = busy.jobs(&done, 0).pop().unwrap();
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
            ..Shared::default()
        });
        assert!(unseen.jobs(&done, 0).is_empty());
        // A status without a time cannot be compared, so it is not shared either.
        let mut timeless = Unseen::new();
        timeless.set_shared(shared(&[]));
        timeless.update(&world(&[("t1", "claude", AgentStatus::Working)]), None);
        timeless.update(&world(&[("t1", "claude", AgentStatus::Done)]), None);
        assert!(timeless.is_unseen(&k("t1")));
        assert!(!timeless.has_pending());
    }

    #[test]
    fn a_pane_that_blinks_out_keeps_its_pending_record() {
        let done = world_at(&[("t1", "claude", AgentStatus::Done, 200)]);
        let mut unseen = Unseen::new();
        unseen.set_shared(shared(&[("t1", 100)]));
        unseen.update(&done, Some(&k("t1")));
        assert!(unseen.has_pending());
        // The pane is missing for a moment (its machine's link is rebuilt): the look still waits to be written.
        let other = world_at(&[("t2", "pi", AgentStatus::Working, 5)]);
        unseen.update(&other, None);
        assert_eq!(pending(&unseen, &other), vec![("t1".to_string(), 200)]);
        // It comes back before the write was made: the document still says 100, but this window showed the finish.
        unseen.set_shared(shared(&[("t1", 100)]));
        assert!(!unseen.update(&done, None));
        assert!(!unseen.is_unseen(&k("t1")));
        // Once the write is made, a pane that is gone for good leaves nothing behind.
        for job in unseen.jobs(&other, 0) {
            unseen.acknowledge(&job);
        }
        unseen.update(&other, None);
        assert!(!unseen.has_pending());
        assert!(!unseen.seen.contains_key(&k("t1")));
    }

    #[test]
    fn a_look_while_the_document_cannot_be_read_waits_for_it() {
        // The document of the machine cannot be read (a slow link): the person looks at a finished agent.
        let done = world_at(&[("t1", "claude", AgentStatus::Done, 200)]);
        let mut unseen = Unseen::new();
        unseen.set_shared(Shared::default());
        unseen.update(&done, Some(&k("t1")));
        // Nothing can be written yet, so nothing asks for a write; the look is kept.
        assert!(!unseen.has_pending());
        // The document can be read again and only knows an older look: the look of this window is written.
        unseen.set_shared(shared(&[("t1", 100)]));
        assert!(unseen.has_pending());
        assert_eq!(pending(&unseen, &done), vec![("t1".to_string(), 200)]);
        assert!(!unseen.update(&done, None));
        assert!(!unseen.is_unseen(&k("t1")));
        // Nothing is concluded without the document: no baseline is written for a pane found while it cannot be read.
        let mut blind = Unseen::new();
        blind.set_shared(Shared::default());
        blind.update(&done, None);
        blind.set_shared(shared(&[]));
        assert!(pending_base(&blind, &done).is_empty());
        blind.update(&done, None);
        assert_eq!(pending_base(&blind, &done), vec![("t1".to_string(), 200)]);
    }

    #[test]
    fn the_first_look_waits_for_a_document_that_can_be_read() {
        // The window starts while the document cannot be read: a finished agent is not judged yet.
        let done = world_at(&[("t1", "claude", AgentStatus::Done, 200)]);
        let mut unseen = Unseen::new();
        unseen.set_shared(Shared::default());
        assert!(!unseen.update(&done, None));
        // The document arrives and says the last look was before the finish: it is news, as at a start with the document.
        unseen.set_shared(shared(&[("t1", 100)]));
        assert!(unseen.update(&done, None));
        assert!(unseen.is_unseen(&k("t1")));
        // The comparison is made once: a later status this window watched without the work is not judged again.
        unseen.see(&k("t1"));
        let later = world_at(&[("t1", "claude", AgentStatus::Done, 300)]);
        unseen.set_shared(shared(&[("t1", 200)]));
        assert!(!unseen.update(&later, None));
    }

    #[test]
    fn a_baseline_of_another_window_does_not_clear_a_mark() {
        // This window saw the work end; the record of its own first look has not reached the document yet. Another
        // window starts, finds the agent done and writes the baseline of that very finish.
        let mut unseen = Unseen::new();
        unseen.set_shared(shared(&[]));
        unseen.update(
            &world_at(&[("t1", "claude", AgentStatus::Working, 100)]),
            None,
        );
        let done = world_at(&[("t1", "claude", AgentStatus::Done, 200)]);
        unseen.update(&done, None);
        assert!(unseen.is_unseen(&k("t1")));
        unseen.set_shared(shared_with_base(&[], &[("t1", 200)]));
        assert!(!unseen.update(&done, None));
        // Nobody showed the finish, so the person still has news.
        assert!(unseen.is_unseen(&k("t1")));
        // Somebody showing it ends the mark, as before.
        unseen.set_shared(shared_with_base(&[("t1", 200)], &[("t1", 200)]));
        assert!(unseen.update(&done, None));
        assert!(!unseen.is_unseen(&k("t1")));
    }

    #[test]
    fn a_baseline_does_not_hide_a_live_finish() {
        // The document already holds a baseline of the finish's own time when this window sees the work end.
        let mut unseen = Unseen::new();
        unseen.set_shared(shared_with_base(&[], &[("t1", 100)]));
        unseen.update(
            &world_at(&[("t1", "claude", AgentStatus::Working, 100)]),
            None,
        );
        unseen.set_shared(shared_with_base(&[], &[("t1", 200)]));
        unseen.update(&world_at(&[("t1", "claude", AgentStatus::Done, 200)]), None);
        assert!(unseen.is_unseen(&k("t1")));
    }

    #[test]
    fn a_window_that_starts_later_reads_a_baseline_as_a_floor() {
        let done = world_at(&[("t1", "claude", AgentStatus::Done, 200)]);
        // The baseline is the finish itself: it was already there when somebody first found it, nothing to mark.
        let mut found = Unseen::new();
        found.set_shared(shared_with_base(&[], &[("t1", 200)]));
        assert!(!found.update(&done, None));
        // The baseline is older than the finish: the agent finished after it, and nobody has looked.
        let mut late = Unseen::new();
        late.set_shared(shared_with_base(&[], &[("t1", 100)]));
        assert!(late.update(&done, None));
        assert!(late.is_unseen(&k("t1")));
        // Either kind of record is enough to know the pane: no baseline is written on top of it.
        assert!(pending_base(&late, &done).is_empty());
        let mut shown = Unseen::new();
        shown.set_shared(shared_with_base(&[("t1", 200)], &[("t1", 100)]));
        assert!(!shown.update(&done, None));
        assert!(!shown.has_pending());
    }

    #[test]
    fn a_machine_reached_through_another_core_shares_the_records_of_its_own_windows() {
        // This window reaches the machine "box" through another core, which names its terminal `box/t2`; a window on "box"
        // itself names the same terminal `t2`, and so does the document.
        let pane_at = |status, since| {
            let mut pane = t::pane("box", "box/t2", "claude", status, "");
            pane.activity.since = Some(since);
            vec![t::machine_on(
                "box",
                vec![t::space("s", "", vec![t::tab("t", vec![pane])])],
            )]
        };
        let machine = t::machine_id("box");
        let pane = t::pane_key("box", "box/t2");
        let records = |at: &[(&str, u64)]| Shared {
            seen: at
                .iter()
                .map(|(address, since)| (record_key(&machine, address), *since))
                .collect(),
            base: Default::default(),
            turns: Default::default(),
            owners: HashSet::from([machine.clone()]),
        };
        // A look of a window on the machine itself covers the finish: no mark after a start.
        let done = pane_at(AgentStatus::Done, 200);
        let mut started = Unseen::new();
        started.set_shared(records(&[("t2", 200)]));
        assert!(!started.update(&done, None));
        // And it ends a mark this window made when it watched the finish.
        let mut live = Unseen::new();
        live.set_shared(records(&[("t2", 100)]));
        live.update(&pane_at(AgentStatus::Working, 100), None);
        live.update(&done, None);
        assert!(live.is_unseen(&pane));
        live.set_shared(records(&[("t2", 200)]));
        assert!(live.update(&done, None));
        assert!(!live.is_unseen(&pane));
        // What this window shows is written under the short address, and the list of terminals uses it too.
        let mut shown = Unseen::new();
        shown.set_shared(records(&[("t2", 100)]));
        shown.update(&done, Some(&pane));
        let job = shown.jobs(&done, 0).pop().unwrap();
        assert_eq!(
            job.seen.into_iter().collect::<Vec<_>>(),
            vec![("t2".to_string(), 200)]
        );
        assert_eq!(
            job.alive.into_iter().collect::<Vec<_>>(),
            vec!["t2".to_string()]
        );
        // The write ends the wait under the same key.
        let job = shown.jobs(&done, 0).pop().unwrap();
        shown.acknowledge(&job);
        assert!(!shown.has_pending());
    }

    #[test]
    fn a_job_names_the_terminals_that_exist_and_the_cut_for_old_records() {
        let done = world_at(&[("t1", "claude", AgentStatus::Done, 200)]);
        let mut unseen = Unseen::new();
        unseen.set_shared(shared(&[]));
        unseen.update(&done, None);
        let now = 5 * PRUNE_AFTER_MS;
        let job = unseen.jobs(&done, now).pop().unwrap();
        assert_eq!(
            job.alive.into_iter().collect::<Vec<_>>(),
            vec!["t1".to_string()]
        );
        // Only a record quiet for a whole day may be dropped.
        assert_eq!(job.prune_before, 4 * PRUNE_AFTER_MS);
        // A clock that has not got that far drops nothing.
        assert_eq!(unseen.jobs(&done, 1).pop().unwrap().prune_before, 0);
    }

    #[test]
    fn an_unseen_idle_finish_draws_as_done() {
        // An agent that finishes on `idle` instead of `done` is marked ready and its row dot draws as `Done`
        // (matching machine cards and folded cards) until the person looks at it.
        let mut unseen = Unseen::new();
        let idle = world(&[("t1", "pi", AgentStatus::Idle)]);
        let pane = &idle[0].workspaces[0].tabs[0].panes[0];
        assert_eq!(unseen.shown_status(pane), AgentStatus::Idle);
        assert_eq!(unseen.level(pane), Some(Level::Recent));
        unseen.update(&world(&[("t1", "pi", AgentStatus::Working)]), None);
        assert!(unseen.update(&idle, None));
        assert!(unseen.is_unseen(&k("t1")));
        assert_eq!(unseen.level(pane), Some(Level::Ready));
        assert_eq!(unseen.shown_status(pane), AgentStatus::Done);
        // Looking at it rests the dot back to idle.
        assert!(unseen.see(&k("t1")));
        assert_eq!(unseen.shown_status(pane), AgentStatus::Idle);
        assert_eq!(unseen.level(pane), Some(Level::Recent));
    }

    #[test]
    fn a_coalesced_turn_marks_by_its_turn_count() {
        // A short turn whose `working` state coalesced between updates still increments `turn`: mark both `Done`
        // and `Idle` finishes when no window showed them yet.
        let mut unseen = Unseen::new();
        unseen.set_shared(shared_turns(&[("t1", 100, 3)]));
        unseen.update(
            &world_turn(&[("t1", "pi", AgentStatus::Done, 100, 3)]),
            None,
        );
        assert!(!unseen.is_unseen(&k("t1")));
        let next_done = world_turn(&[("t1", "pi", AgentStatus::Done, 200, 4)]);
        assert!(unseen.update(&next_done, None));
        assert!(unseen.is_unseen(&k("t1")));
        assert_eq!(
            unseen.shown_status(&next_done[0].workspaces[0].tabs[0].panes[0]),
            AgentStatus::Done
        );
        unseen.see(&k("t1"));
        // Same when the coalesced turn finishes on `idle`, or when `status` arrives before `turn`.
        let status_first = world_turn(&[("t1", "pi", AgentStatus::Idle, 300, 4)]);
        assert!(!unseen.update(&status_first, None));
        let turn_second = world_turn(&[("t1", "pi", AgentStatus::Idle, 300, 5)]);
        assert!(unseen.update(&turn_second, None));
        assert!(unseen.is_unseen(&k("t1")));
        assert_eq!(
            unseen.shown_status(&turn_second[0].workspaces[0].tabs[0].panes[0]),
            AgentStatus::Done
        );
        // `Blocked -> Working -> Done` coalesced (turn rose while away from `working`).
        unseen.update(
            &world_turn(&[("t1", "pi", AgentStatus::Blocked, 350, 5)]),
            None,
        );
        assert!(!unseen.is_unseen(&k("t1")));
        assert!(unseen.update(
            &world_turn(&[("t1", "pi", AgentStatus::Done, 400, 6)]),
            None,
        ));
        assert!(unseen.is_unseen(&k("t1")));
        // `Working -> Blocked -> Done` without a new working turn keeps the turn count it already had on `Blocked`,
        // so leaving the question directly to `Done` is not falsely marked.
        unseen.update(
            &world_turn(&[("t1", "pi", AgentStatus::Working, 450, 6)]),
            None,
        );
        unseen.update(
            &world_turn(&[("t1", "pi", AgentStatus::Blocked, 460, 7)]),
            None,
        );
        assert!(!unseen.update(
            &world_turn(&[("t1", "pi", AgentStatus::Done, 470, 7)]),
            None,
        ));
        assert!(!unseen.is_unseen(&k("t1")));
        // A late `turn` event for a finish that was already looked at (same `since`) does not re-mark it.
        unseen.update(
            &world_turn(&[("t1", "pi", AgentStatus::Working, 500, 7)]),
            None,
        );
        unseen.update(
            &world_turn(&[("t1", "pi", AgentStatus::Done, 600, 7)]),
            Some(&k("t1")),
        );
        assert!(!unseen.is_unseen(&k("t1")));
        assert!(!unseen.update(
            &world_turn(&[("t1", "pi", AgentStatus::Done, 600, 8)]),
            None,
        ));
        assert!(!unseen.is_unseen(&k("t1")));
    }

    #[test]
    fn a_background_window_leaves_the_chosen_pane_marked() {
        let pane_key = k("t1");
        assert_eq!(looking(true, Some(&pane_key)), Some(pane_key.as_str()));
        assert_eq!(looking(false, Some(&pane_key)), None);
        assert_eq!(looking(true, None), None);
        // The person starts work while the window is in front, then switches to another app (`window_active == false`).
        let mut unseen = Unseen::new();
        unseen.set_shared(shared_turns(&[("t1", 50, 2)]));
        let working = world_turn(&[("t1", "pi", AgentStatus::Working, 100, 2)]);
        unseen.update(&working, looking(true, Some(&pane_key)));
        for job in unseen.jobs(&working, 0) {
            unseen.acknowledge(&job);
        }
        // The turn finishes while the window is in the background: it is marked and no `seen` record is queued.
        let done = world_turn(&[("t1", "pi", AgentStatus::Done, 200, 3)]);
        assert!(unseen.update(&done, looking(false, Some(&pane_key))));
        assert!(unseen.is_unseen(&pane_key));
        assert!(!unseen.has_pending());
        // Bringing the window back clears the mark and queues the shared `seen` record with the new turn count.
        assert!(unseen.see(&pane_key));
        assert!(!unseen.is_unseen(&pane_key));
        let job = unseen.jobs(&done, 0).pop().unwrap();
        assert_eq!(job.seen.get("t1"), Some(&200));
        assert_eq!(job.turns.get("t1"), Some(&(200, 3)));
    }
}
