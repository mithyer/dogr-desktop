//! The "who looked at which terminal" document that every Dogr window following the same core shares.
//!
//! A finished turn is news only until somebody looks at the terminal. Each window used to keep that memory for itself, so
//! two windows (two computers, or a window left open next to the one in use) disagreed about which agents are "ready".
//! The core keeps one small document per machine, `dogr-seen`, with two maps from a terminal's address to a time (the
//! core's own `status_ms`, so no clock of ours is involved) of the status the terminal had:
//!
//! - `seen`: a window **showed** the terminal in that status. A window that holds a mark of a finish that is not newer
//!   than this drops the mark.
//! - `base`: a window **found** the terminal in that status and nobody had said anything about it yet. It is a floor
//!   for a window that starts later ("what finished after this is news") and never clears a mark: the window that
//!   wrote it did not show anything.
//!
//! A third map, `turns` (written since 2026-12-20), holds the core's count of ended turns at the newest of those times, as
//! `[status_ms, turn]`. A status time also moves when a program only changes its word (`done` again after a helper's
//! question), so a window that starts later uses the count to tell a finished turn from such a change. An older Dogr does
//! not write it; its count is then for an older time than the newest record and is not used (see [`TurnAt`]).
//!
//! A terminal is written under the address it has on its own machine's core (`t2`), never under the longer one a core
//! that reaches the machine gives it (`box/t2`): every window that follows the machine, directly or through another core,
//! must find the same record ([`local_address`]). Dogr 0.4.5 and older wrote the longer form; it is still read.
//!
//! This file is plain data and the compare-and-set write; the rules of what counts as seen are in `unseen.rs`, the wiring
//! (when to write, on which thread) in `ui/seen_area.rs`.

use crate::identity::{machine_key, pane_key_in};
use dogr_hc::feed::SEEN_DOCUMENT;
use dogr_shell::commands::Terminals;
use dogr_shell::herdr::DocumentSnapshot;
use dogr_shell::{CallOptions, Document, ErrorKind, ScopedMachineId};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::time::Duration;

/// A terminal's count of ended turns at one of its status times: `(status_ms, turn)`. The count belongs to that time
/// only: it says something about a record only when the record has the same time.
pub type TurnAt = (u64, u64);

/// The version of the Dogr format of the document, independent of the core's own compare-and-set version.
const SCHEMA: u32 = 1;
/// How often one background job reads and writes again after another client got in between.
const ATTEMPTS: usize = 4;
/// A document call must not wait for an unreachable machine indefinitely.
const TIMEOUT: Duration = Duration::from_secs(3);
/// The most terminals a document keeps records of; the oldest are dropped first (a terminal that is gone is dropped
/// earlier, see [`Job::merged`]).
pub const MAX_ENTRIES: usize = 2000;
/// How long the record of a terminal that the writer does not see is kept: a day. The writer's picture of the machine
/// can be a moment old, so a terminal that was just created by another window must not lose its record for being
/// missing from it; only a record that has also been quiet for this long is dropped as the record of a gone terminal.
pub const PRUNE_AFTER_MS: u64 = 24 * 60 * 60 * 1000;

/// The stored format. Unknown fields are ignored, so a later Dogr may add some; a different `schema` makes the document
/// unusable here and it is never written over.
#[derive(Serialize, Deserialize)]
struct Wire {
    /// The version of the Dogr format.
    schema: u32,
    /// For each terminal address of the machine, the `status_ms` its status had when a window last showed it.
    #[serde(default)]
    seen: BTreeMap<String, u64>,
    /// For each terminal address, the `status_ms` of the status a window found when nobody had said anything yet.
    #[serde(default)]
    base: BTreeMap<String, u64>,
    /// For each terminal address, the count of ended turns at the newest time a window wrote for it, as
    /// `[status_ms, turn]`. Left out when empty, so a document of a window that has no counts looks as before.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    turns: BTreeMap<String, TurnAt>,
}

/// The maps of one document, by terminal address.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Records {
    /// The status that was shown (see the module's text).
    pub seen: BTreeMap<String, u64>,
    /// The status that was found first (see the module's text).
    pub base: BTreeMap<String, u64>,
    /// The count of ended turns at the newest time written with one (see the module's text).
    pub turns: BTreeMap<String, TurnAt>,
}

impl Records {
    /// The newest time that any map holds for an address, 0 for none.
    ///
    /// # Parameters
    /// - `address`: the terminal's address.
    fn newest(&self, address: &str) -> u64 {
        let seen = self.seen.get(address).copied().unwrap_or(0);
        let base = self.base.get(address).copied().unwrap_or(0);
        let turn = self.turns.get(address).map_or(0, |(at, _)| *at);
        seen.max(base).max(turn)
    }

    /// Every address any map knows, once.
    fn addresses(&self) -> BTreeSet<String> {
        self.seen
            .keys()
            .chain(self.base.keys())
            .chain(self.turns.keys())
            .cloned()
            .collect()
    }

    /// Drops an address from every map.
    ///
    /// # Parameters
    /// - `address`: the terminal's address.
    fn remove(&mut self, address: &str) {
        self.seen.remove(address);
        self.base.remove(address);
        self.turns.remove(address);
    }
}

/// The address a terminal has on its own machine's core.
///
/// A core names the terminals of a machine it reaches `<machine>/<address>` and its own terminals by the bare address,
/// which never holds a `/`. The document of a machine is kept by that machine's own core, so the bare address is the one
/// every window agrees on, whatever core it reaches the machine through.
///
/// # Parameters
/// - `address`: a terminal address as some core gives it (`t2`, `box/t2`).
///
/// # Returns
/// What follows the first `/`, or the whole address when it has none.
// TEST:seen_share::tests[an_address_is_written_as_its_own_core_names_it]
pub fn local_address(address: &str) -> &str {
    address.split_once('/').map_or(address, |(_, rest)| rest)
}

/// The key under which a window keeps the records of a terminal: its machine and the terminal's address on that machine's
/// own core. For a terminal of the core's own machine this is the pane's key; for one reached through another core it is
/// not (the pane's key holds the longer address).
///
/// # Parameters
/// - `owner`: the machine whose document holds the records.
/// - `address`: the terminal's address, in either form.
///
/// # Returns
/// The key, as [`read`] gives it.
// TEST:seen_share::tests[an_address_is_written_as_its_own_core_names_it]
pub fn record_key(owner: &ScopedMachineId, address: &str) -> String {
    pane_key_in(&machine_key(owner), local_address(address))
}

/// Reads the records out of a document.
///
/// # Parameters
/// - `doc`: the document as the core gave it.
///
/// # Returns
/// The records (empty for a document nobody wrote yet), or `None` when the format is not one this Dogr can read: such a
/// document is neither used nor overwritten.
// TEST:seen_share::tests[a_document_of_another_format_is_not_read, a_document_nobody_wrote_is_empty, counts_of_turns_go_with_their_times]
fn decode(doc: &Document) -> Option<Records> {
    if doc.version == 0 && doc.value.is_null() {
        return Some(Records::default());
    }
    let wire: Wire = serde_json::from_value(doc.value.clone()).ok()?;
    (doc.version != 0 && wire.schema == SCHEMA).then_some(Records {
        seen: wire.seen,
        base: wire.base,
        turns: wire.turns,
    })
}

/// What the documents of all machines say, in the keys the window uses.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shared {
    /// The `seen` record of each terminal by its record key ([`record_key`]).
    pub seen: HashMap<String, u64>,
    /// The `base` record of each terminal by the terminal's key.
    pub base: HashMap<String, u64>,
    /// The count of ended turns of each terminal at the newest time written with one, by the terminal's key.
    pub turns: HashMap<String, TurnAt>,
    /// The machines whose document can be read and written now. A machine that is not here (a Rex server, a machine that
    /// does not answer, a document of another format) keeps its marks to this window.
    pub owners: HashSet<ScopedMachineId>,
}

/// Reads every machine's `dogr-seen` document out of the watch's snapshot.
///
/// # Parameters
/// - `documents`: the documents of the last watch step.
///
/// # Returns
/// The records and the machines that can take part. A terminal written in both address forms (by an older Dogr through
/// another core, and by a newer one) gets the newer time of the two.
// TEST:seen_share::tests[records_are_read_by_the_key_of_the_terminal, a_document_of_another_format_is_not_read, an_address_is_written_as_its_own_core_names_it, counts_of_turns_go_with_their_times]
pub fn read(documents: &DocumentSnapshot) -> Shared {
    let mut shared = Shared::default();
    for entry in documents
        .entries
        .iter()
        .filter(|entry| entry.name == SEEN_DOCUMENT)
    {
        // `None` is a machine that could not be read now, never an empty document: nothing is written on top of it.
        let Some(records) = entry.document.as_ref().and_then(decode) else {
            continue;
        };
        let machine = machine_key(&entry.machine);
        for (address, at) in records.seen {
            let known = shared
                .seen
                .entry(pane_key_in(&machine, local_address(&address)))
                .or_default();
            *known = (*known).max(at);
        }
        for (address, at) in records.base {
            let known = shared
                .base
                .entry(pane_key_in(&machine, local_address(&address)))
                .or_default();
            *known = (*known).max(at);
        }
        for (address, at) in records.turns {
            // The newer time wins, as for the records it belongs to.
            let known = shared
                .turns
                .entry(pane_key_in(&machine, local_address(&address)))
                .or_default();
            *known = (*known).max(at);
        }
        shared.owners.insert(entry.machine.clone());
    }
    shared
}

/// One background write: the records of one machine that the document does not hold yet.
#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    /// The machine whose core holds the document.
    pub owner: ScopedMachineId,
    /// The statuses this window showed: terminal address ([`local_address`]) to the `status_ms` that was shown.
    pub seen: BTreeMap<String, u64>,
    /// The statuses this window found first: terminal address ([`local_address`]) to the `status_ms` that was found.
    pub base: BTreeMap<String, u64>,
    /// The counts of ended turns this window knew at those times: terminal address ([`local_address`]) to
    /// `(status_ms, turn)`.
    pub turns: BTreeMap<String, TurnAt>,
    /// The addresses ([`local_address`]) of the terminals the machine has now. Empty means "unknown": nothing is dropped.
    /// A record in the older, longer form is never among them, so it goes once it has been quiet for a day.
    pub alive: BTreeSet<String>,
    /// A record of an address that is not in `alive` is dropped when it is older than this (a `status_ms`; 0 drops none).
    pub prune_before: u64,
}

/// Distinguishes a version race (read again now) from a failed write (try later).
enum WriteFailure {
    /// Another client changed the document after our read.
    Conflict,
    /// A transport or document error that is not a version race.
    Unavailable,
}

impl Job {
    /// Reads the document, merges the records in and writes it back; again when another client got in between.
    ///
    /// # Parameters
    /// - `terminals`: the handle of the connection through which the owning core is reached.
    ///
    /// # Returns
    /// The document as it is now (written, or already holding everything), or `None` when the records must stay pending
    /// (not reachable, unreadable format, or too many races).
    // TEST:seen_share::tests[a_conflict_reads_again_and_keeps_the_newer_records]
    pub fn save(&self, terminals: &dyn Terminals) -> Option<Document> {
        let on = Some(self.owner.machine.as_str());
        self.merge_save(
            || {
                terminals
                    .document(on, SEEN_DOCUMENT, CallOptions::with_timeout(TIMEOUT))
                    .ok()
            },
            |version, value| {
                // A write whose reply is lost may have been applied; the next attempt reads the document first, so
                // nothing is written on top of a guess.
                terminals
                    .document_set(
                        on,
                        SEEN_DOCUMENT,
                        version,
                        &value,
                        CallOptions::with_timeout(TIMEOUT),
                    )
                    .map_err(|error| {
                        if error.kind == ErrorKind::Conflict {
                            WriteFailure::Conflict
                        } else {
                            WriteFailure::Unavailable
                        }
                    })
            },
        )
    }

    /// Runs the compare-and-set loop over the supplied read and write operations.
    ///
    /// # Parameters
    /// - `read`: reads the document now; `None` when it could not be read.
    /// - `write`: writes the given value over the given version; a [`WriteFailure::Conflict`] means read again.
    ///
    /// # Returns
    /// The document that holds everything of this job (the one that was read when it already did, else the one that was
    /// written), or `None` when nothing could be written: no read, an unusable format, a failed write or [`ATTEMPTS`]
    /// lost races.
    // TEST:seen_share::tests[nothing_is_written_when_the_document_already_says_it, a_conflict_reads_again_and_keeps_the_newer_records, a_failed_write_or_an_unreadable_document_stays_pending, the_conflict_loop_gives_up_after_a_few_tries]
    fn merge_save(
        &self,
        mut read: impl FnMut() -> Option<Document>,
        mut write: impl FnMut(u64, serde_json::Value) -> Result<Document, WriteFailure>,
    ) -> Option<Document> {
        for _ in 0..ATTEMPTS {
            let doc = read()?;
            let current = decode(&doc)?;
            let next = self.merged(&current);
            if next == current {
                return Some(doc);
            }
            let value = serde_json::to_value(Wire {
                schema: SCHEMA,
                seen: next.seen,
                base: next.base,
                turns: next.turns,
            })
            .ok()?;
            match write(doc.version, value) {
                Err(WriteFailure::Conflict) => continue,
                result => return result.ok(),
            }
        }
        None
    }

    /// The records that follow from the document's current ones.
    ///
    /// The newer time wins for each address in each map (a time never goes back: somebody may have looked later than we
    /// did). The records of a terminal that is not in `alive` are dropped only when they are also older than
    /// `prune_before`: `alive` is this window's picture of the machine, which can be a moment behind another window that
    /// has just created a terminal, so a missing address alone proves nothing. What is over [`MAX_ENTRIES`] goes oldest
    /// first.
    ///
    /// # Parameters
    /// - `current`: the records now in the document.
    ///
    /// # Returns
    /// The records to write.
    // TEST:seen_share::tests[the_newer_time_wins, records_of_gone_terminals_are_dropped, a_terminal_the_writer_has_not_seen_yet_keeps_its_record, the_document_stays_small, counts_of_turns_go_with_their_times]
    fn merged(&self, current: &Records) -> Records {
        let mut next = current.clone();
        for (address, at) in &self.seen {
            let known = next.seen.entry(address.clone()).or_default();
            *known = (*known).max(*at);
        }
        for (address, at) in &self.base {
            let known = next.base.entry(address.clone()).or_default();
            *known = (*known).max(*at);
        }
        // A count goes with its time: the one of the newer time wins.
        for (address, at) in &self.turns {
            let known = next.turns.entry(address.clone()).or_default();
            *known = (*known).max(*at);
        }
        if !self.alive.is_empty() {
            for address in next.addresses() {
                if !self.alive.contains(&address) && next.newest(&address) < self.prune_before {
                    next.remove(&address);
                }
            }
        }
        let addresses = next.addresses();
        if addresses.len() > MAX_ENTRIES {
            let mut by_time: Vec<(u64, String)> = addresses
                .into_iter()
                .map(|address| (next.newest(&address), address))
                .collect();
            by_time.sort();
            let surplus = by_time.len() - MAX_ENTRIES;
            for (_, address) in by_time.into_iter().take(surplus) {
                next.remove(&address);
            }
        }
        next
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing as t;
    use dogr_shell::herdr::WatchedDocument;
    use serde_json::{Value, json};

    /// A document as the core stores it, with a `seen` map and a `base` map.
    fn doc2(version: u64, seen: Value, base: Value) -> Document {
        let value = if version == 0 {
            Value::Null
        } else {
            json!({"schema": SCHEMA, "seen": seen, "base": base})
        };
        Document { version, value }
    }

    /// A document with only a `seen` map.
    fn doc(version: u64, seen: Value) -> Document {
        doc2(version, seen, json!({}))
    }

    /// A map of records from pairs.
    fn map(pairs: &[(&str, u64)]) -> BTreeMap<String, u64> {
        pairs.iter().map(|(a, s)| (a.to_string(), *s)).collect()
    }

    /// Records with these two maps and no counts of turns.
    fn records_of(seen: &[(&str, u64)], base: &[(&str, u64)]) -> Records {
        Records {
            seen: map(seen),
            base: map(base),
            turns: BTreeMap::new(),
        }
    }

    /// A job for the machine "this" with these `seen` records, these terminals alive and nothing old enough to prune.
    fn job(entries: &[(&str, u64)], alive: &[&str]) -> Job {
        Job {
            owner: t::machine_id("this"),
            seen: map(entries),
            base: BTreeMap::new(),
            turns: BTreeMap::new(),
            alive: alive.iter().map(|a| a.to_string()).collect(),
            prune_before: 0,
        }
    }

    /// The `seen` records of a document.
    fn records(doc: &Document) -> Vec<(String, u64)> {
        decode(doc).unwrap().seen.into_iter().collect()
    }

    #[test]
    fn a_document_nobody_wrote_is_empty() {
        assert_eq!(decode(&doc(0, Value::Null)), Some(Records::default()));
    }

    #[test]
    fn a_document_of_another_format_is_not_read() {
        // A later schema is never read and so never written over.
        let later = Document {
            version: 3,
            value: json!({"schema": 2, "seen": {"t1": 5}}),
        };
        assert_eq!(decode(&later), None);
        let junk = Document {
            version: 3,
            value: json!("text"),
        };
        assert_eq!(decode(&junk), None);
        // A field a later Dogr added to the same schema is ignored.
        let extra = Document {
            version: 2,
            value: json!({"schema": 1, "seen": {"t1": 5}, "more": true}),
        };
        assert_eq!(records(&extra), vec![("t1".to_string(), 5)]);
        // A document written before `base` existed reads as having none.
        assert_eq!(decode(&extra).unwrap().base, BTreeMap::new());
    }

    #[test]
    fn counts_of_turns_go_with_their_times() {
        // A document of an older Dogr has none.
        assert!(decode(&doc(2, json!({"t1": 5}))).unwrap().turns.is_empty());
        let written = Document {
            version: 4,
            value: json!({"schema": 1, "seen": {"t1": 500}, "turns": {"t1": [500, 3]}}),
        };
        assert_eq!(decode(&written).unwrap().turns.get("t1"), Some(&(500, 3)));
        // Read under the machine's own address; of two forms the one of the newer time wins.
        let machine = t::machine_id("box");
        let snapshot = DocumentSnapshot {
            epoch: 1,
            seq: 1,
            entries: vec![WatchedDocument {
                machine: machine.clone(),
                name: SEEN_DOCUMENT.to_owned(),
                document: Some(Document {
                    version: 5,
                    value: json!({"schema": 1, "seen": {"t2": 500}, "turns": {"t2": [500, 3], "mac/t2": [400, 2]}}),
                }),
            }],
        };
        let shared = read(&snapshot);
        assert_eq!(
            shared.turns.get(&record_key(&machine, "t2")),
            Some(&(500, 3))
        );
        // A write keeps the count of the newer time, and the count goes with its terminal's records.
        let mut current = records_of(&[("t1", 500), ("t8", 6)], &[]);
        current.turns = [("t1".to_string(), (500, 3)), ("t8".to_string(), (6, 1))].into();
        let mut job = job(&[("t1", 700)], &["t1"]);
        job.turns = [("t1".to_string(), (700, 4))].into();
        job.prune_before = 100;
        let next = job.merged(&current);
        assert_eq!(next.turns.get("t1"), Some(&(700, 4)));
        assert!(
            !next.turns.contains_key("t8"),
            "a gone terminal takes its count with it"
        );
        job.turns = [("t1".to_string(), (300, 2))].into();
        assert_eq!(job.merged(&current).turns.get("t1"), Some(&(500, 3)));
        // The written document holds the counts; one without counts leaves the field out.
        let saved = job
            .merge_save(
                || Some(doc(1, json!({}))),
                |version, value| {
                    Ok(Document {
                        version: version + 1,
                        value,
                    })
                },
            )
            .unwrap();
        assert_eq!(saved.value["turns"]["t1"], json!([300, 2]));
        job.turns.clear();
        let bare = job
            .merge_save(
                || Some(doc(1, json!({}))),
                |version, value| {
                    Ok(Document {
                        version: version + 1,
                        value,
                    })
                },
            )
            .unwrap();
        assert!(bare.value.get("turns").is_none());
    }

    #[test]
    fn records_are_read_by_the_key_of_the_terminal() {
        let machine = t::machine("this", vec![]);
        let snapshot = DocumentSnapshot {
            epoch: 1,
            seq: 1,
            entries: vec![
                WatchedDocument {
                    machine: machine.id.clone(),
                    name: SEEN_DOCUMENT.to_owned(),
                    document: Some(doc2(2, json!({"t1": 100, "box/t2": 7}), json!({"t3": 40}))),
                },
                // Another document of the same machine is not this one.
                WatchedDocument {
                    machine: machine.id.clone(),
                    name: "dogr-workspaces".to_owned(),
                    document: Some(doc(1, json!({"t9": 1}))),
                },
            ],
        };
        let shared = read(&snapshot);
        assert_eq!(shared.seen.get(&t::pane_key("this", "t1")), Some(&100));
        // A longer address (written by an older Dogr through another core) is read under the machine's own address.
        assert_eq!(shared.seen.get(&t::pane_key("this", "t2")), Some(&7));
        assert_eq!(shared.seen.len(), 2);
        assert_eq!(shared.base.get(&t::pane_key("this", "t3")), Some(&40));
        assert_eq!(shared.base.len(), 1);
        assert!(shared.owners.contains(&machine.id));
        // A machine whose document could not be read takes no part and nothing is written to it.
        let unread = DocumentSnapshot {
            epoch: 1,
            seq: 2,
            entries: vec![WatchedDocument {
                machine: machine.id.clone(),
                name: SEEN_DOCUMENT.to_owned(),
                document: None,
            }],
        };
        assert_eq!(read(&unread), Shared::default());
    }

    #[test]
    fn an_address_is_written_as_its_own_core_names_it() {
        assert_eq!(local_address("t2"), "t2");
        assert_eq!(local_address("box/t2"), "t2");
        // A terminal of the core's own machine and the same terminal reached through another core share one key.
        let machine = t::machine_id("box");
        assert_eq!(record_key(&machine, "box/t2"), record_key(&machine, "t2"));
        assert_eq!(record_key(&machine, "t2"), t::pane_key("box", "t2"));
        // A document that holds both forms (an older Dogr through another core, a newer one) gives the newer time.
        let snapshot = DocumentSnapshot {
            epoch: 1,
            seq: 1,
            entries: vec![WatchedDocument {
                machine: machine.clone(),
                name: SEEN_DOCUMENT.to_owned(),
                document: Some(doc2(
                    3,
                    json!({"t2": 300, "mac/t2": 500, "mac/t3": 40}),
                    json!({"mac/t2": 100, "t2": 90}),
                )),
            }],
        };
        let shared = read(&snapshot);
        assert_eq!(shared.seen.get(&record_key(&machine, "t2")), Some(&500));
        assert_eq!(shared.seen.get(&record_key(&machine, "t3")), Some(&40));
        assert_eq!(shared.seen.len(), 2);
        assert_eq!(shared.base.get(&record_key(&machine, "t2")), Some(&100));
    }

    #[test]
    fn the_newer_time_wins() {
        let current = records_of(&[("t1", 500), ("t2", 10)], &[("t1", 400), ("t4", 8)]);
        let mut job = job(&[("t1", 300), ("t2", 20), ("t3", 1)], &[]);
        job.base = map(&[("t4", 9), ("t5", 2)]);
        let next = job.merged(&current);
        assert_eq!(
            next.seen.into_iter().collect::<Vec<_>>(),
            vec![
                ("t1".to_string(), 500),
                ("t2".to_string(), 20),
                ("t3".to_string(), 1)
            ]
        );
        // The two maps are kept apart: a `base` time never becomes a `seen` time.
        assert_eq!(
            next.base.into_iter().collect::<Vec<_>>(),
            vec![
                ("t1".to_string(), 400),
                ("t4".to_string(), 9),
                ("t5".to_string(), 2)
            ]
        );
    }

    #[test]
    fn records_of_gone_terminals_are_dropped() {
        // t8 is gone and quiet since long before the cut; t1 is alive.
        let current = records_of(&[("t1", 5), ("t8", 6)], &[("t8", 4), ("t7", 3)]);
        let mut job = job(&[("t2", 90)], &["t1", "t2"]);
        job.prune_before = 50;
        let next = job.merged(&current);
        assert_eq!(
            next.seen.keys().cloned().collect::<Vec<_>>(),
            vec!["t1".to_string(), "t2".to_string()]
        );
        // The `base` record of a gone terminal goes too.
        assert!(next.base.is_empty());
        // With no list of what exists nothing is dropped.
        job.alive.clear();
        assert_eq!(job.merged(&current).addresses().len(), 4);
    }

    #[test]
    fn a_terminal_the_writer_has_not_seen_yet_keeps_its_record() {
        // Another window created t9 and recorded it a moment ago; this writer's list of terminals is older than that.
        let current = records_of(&[("t9", 1_000)], &[]);
        let mut job = job(&[("t1", 900)], &["t1"]);
        job.prune_before = 100;
        let next = job.merged(&current);
        assert_eq!(next.seen.get("t9"), Some(&1_000));
        // Only a record that is also older than the cut is dropped.
        job.prune_before = 2_000;
        assert!(!job.merged(&current).seen.contains_key("t9"));
    }

    #[test]
    fn the_document_stays_small() {
        let current = Records {
            seen: (0..MAX_ENTRIES as u64)
                .map(|n| (format!("t{n}"), n + 10))
                .collect(),
            base: BTreeMap::new(),
            turns: BTreeMap::new(),
        };
        let next = job(&[("new", 1_000_000)], &[]).merged(&current);
        assert_eq!(next.addresses().len(), MAX_ENTRIES);
        assert!(next.seen.contains_key("new"));
        // The oldest went.
        assert!(!next.seen.contains_key("t0"));
    }

    #[test]
    fn nothing_is_written_when_the_document_already_says_it() {
        let job = job(&[("t1", 5)], &[]);
        let current = doc(4, json!({"t1": 9}));
        let saved = job.merge_save(
            || Some(current.clone()),
            |_, _| panic!("a document that holds everything is not written"),
        );
        assert_eq!(saved, Some(current));
    }

    #[test]
    fn a_conflict_reads_again_and_keeps_the_newer_records() {
        let job = job(&[("t1", 50)], &[]);
        let mut reads = vec![doc(1, json!({})), doc(2, json!({"t2": 70}))].into_iter();
        let mut written = Vec::new();
        let saved = job
            .merge_save(
                || reads.next(),
                |version, value| {
                    written.push(version);
                    if version == 1 {
                        return Err(WriteFailure::Conflict);
                    }
                    Ok(Document {
                        version: version + 1,
                        value,
                    })
                },
            )
            .unwrap();
        assert_eq!(written, vec![1, 2]);
        // The record the other client wrote in between is still there.
        assert_eq!(
            records(&saved),
            vec![("t1".to_string(), 50), ("t2".to_string(), 70)]
        );
    }

    #[test]
    fn a_failed_write_or_an_unreadable_document_stays_pending() {
        let job = job(&[("t1", 5)], &[]);
        assert!(
            job.merge_save(
                || Some(doc(1, json!({}))),
                |_, _| Err(WriteFailure::Unavailable)
            )
            .is_none()
        );
        assert!(
            job.merge_save(
                || Some(Document {
                    version: 2,
                    value: json!({"schema": 9})
                }),
                |_, _| panic!("a document of another format is never written over")
            )
            .is_none()
        );
        assert!(
            job.merge_save(
                || None,
                |_, _| panic!("nothing is written when nothing could be read")
            )
            .is_none()
        );
    }

    #[test]
    fn the_conflict_loop_gives_up_after_a_few_tries() {
        let job = job(&[("t1", 5)], &[]);
        let mut tries = 0;
        let saved = job.merge_save(
            || Some(doc(1, json!({}))),
            |_, _| {
                tries += 1;
                Err(WriteFailure::Conflict)
            },
        );
        assert!(saved.is_none());
        assert_eq!(tries, ATTEMPTS);
    }
}
