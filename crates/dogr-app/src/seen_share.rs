//! The "who looked at which terminal" document that every Dogr window following the same core shares.
//!
//! A finished turn is news only until somebody looks at the terminal. Each window used to keep that memory for itself, so
//! two windows (two computers, or a window left open next to the one in use) disagreed about which agents are "ready".
//! The core keeps one small document per machine, `dogr-seen`, that maps a terminal's address to the time (the core's own
//! `status_ms`, so no clock of ours is involved) of the status the terminal had when a window last showed it. A window
//! that sees a record at least as new as a finish drops its own mark of that finish; a window that starts later reads the
//! records to learn what finished while it was away.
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

/// The version of the Dogr format of the document, independent of the core's own compare-and-set version.
const SCHEMA: u32 = 1;
/// How often one background job reads and writes again after another client got in between.
const ATTEMPTS: usize = 4;
/// A document call must not wait for an unreachable machine indefinitely.
const TIMEOUT: Duration = Duration::from_secs(3);
/// The most records a document keeps; the oldest are dropped first (a record of a terminal that is gone is dropped
/// earlier, see [`Job::merged`]).
pub const MAX_ENTRIES: usize = 2000;

/// The stored format. Unknown fields are ignored, so a later Dogr may add some; a different `schema` makes the document
/// unusable here and it is never written over.
#[derive(Serialize, Deserialize)]
struct Wire {
    /// The version of the Dogr format.
    schema: u32,
    /// For each terminal address of the machine, the `status_ms` its status had when it was last shown.
    #[serde(default)]
    seen: BTreeMap<String, u64>,
}

/// Reads the records out of a document.
///
/// # Parameters
/// - `doc`: the document as the core gave it.
///
/// # Returns
/// The records (empty for a document nobody wrote yet), or `None` when the format is not one this Dogr can read: such a
/// document is neither used nor overwritten.
// TEST:seen_share::tests[a_document_of_another_format_is_not_read, a_document_nobody_wrote_is_empty]
fn decode(doc: &Document) -> Option<BTreeMap<String, u64>> {
    if doc.version == 0 && doc.value.is_null() {
        return Some(BTreeMap::new());
    }
    let wire: Wire = serde_json::from_value(doc.value.clone()).ok()?;
    (doc.version != 0 && wire.schema == SCHEMA).then_some(wire.seen)
}

/// What the documents of all machines say, in the keys the window uses.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shared {
    /// The record of each terminal by the terminal's key ([`pane_key_in`]).
    pub seen: HashMap<String, u64>,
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
/// The records and the machines that can take part.
// TEST:seen_share::tests[records_are_read_by_the_key_of_the_terminal, a_document_of_another_format_is_not_read]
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
        for (address, since) in records {
            shared.seen.insert(pane_key_in(&machine, &address), since);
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
    /// The records to put in: terminal address to the `status_ms` that was shown.
    pub entries: BTreeMap<String, u64>,
    /// The addresses of the terminals the machine has now; a record of any other address is dropped when the document is
    /// written. Empty means "unknown": nothing is dropped.
    pub alive: BTreeSet<String>,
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
                seen: next,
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
    /// The newer time wins for each address (a time never goes back: somebody may have looked later than we did), the
    /// records of terminals that are gone are dropped, and what is over [`MAX_ENTRIES`] goes oldest first.
    ///
    /// # Parameters
    /// - `current`: the records now in the document.
    // TEST:seen_share::tests[the_newer_time_wins, records_of_gone_terminals_are_dropped, the_document_stays_small]
    fn merged(&self, current: &BTreeMap<String, u64>) -> BTreeMap<String, u64> {
        let mut next = current.clone();
        for (address, since) in &self.entries {
            let at = next.entry(address.clone()).or_default();
            *at = (*at).max(*since);
        }
        if !self.alive.is_empty() {
            next.retain(|address, _| self.alive.contains(address));
        }
        if next.len() > MAX_ENTRIES {
            let mut by_time: Vec<(u64, String)> =
                next.iter().map(|(a, t)| (*t, a.clone())).collect();
            by_time.sort();
            for (_, address) in by_time.into_iter().take(next.len() - MAX_ENTRIES) {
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

    /// A document as the core stores it.
    fn doc(version: u64, seen: Value) -> Document {
        let value = if version == 0 {
            Value::Null
        } else {
            json!({"schema": SCHEMA, "seen": seen})
        };
        Document { version, value }
    }

    /// A job for the machine "this" with these records.
    fn job(entries: &[(&str, u64)], alive: &[&str]) -> Job {
        Job {
            owner: t::machine_id("this"),
            entries: entries.iter().map(|(a, s)| (a.to_string(), *s)).collect(),
            alive: alive.iter().map(|a| a.to_string()).collect(),
        }
    }

    /// The records of a document.
    fn records(doc: &Document) -> Vec<(String, u64)> {
        decode(doc).unwrap().into_iter().collect()
    }

    #[test]
    fn a_document_nobody_wrote_is_empty() {
        assert_eq!(decode(&doc(0, Value::Null)), Some(BTreeMap::new()));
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
                    document: Some(doc(2, json!({"t1": 100, "box/t2": 7}))),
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
        assert_eq!(shared.seen.get(&t::pane_key("this", "box/t2")), Some(&7));
        assert_eq!(shared.seen.len(), 2);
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
    fn the_newer_time_wins() {
        let current = BTreeMap::from([("t1".to_string(), 500), ("t2".to_string(), 10)]);
        let next = job(&[("t1", 300), ("t2", 20), ("t3", 1)], &[]).merged(&current);
        assert_eq!(
            next.into_iter().collect::<Vec<_>>(),
            vec![
                ("t1".to_string(), 500),
                ("t2".to_string(), 20),
                ("t3".to_string(), 1)
            ]
        );
    }

    #[test]
    fn records_of_gone_terminals_are_dropped() {
        let current = BTreeMap::from([("t1".to_string(), 5), ("t8".to_string(), 6)]);
        let next = job(&[("t2", 9)], &["t1", "t2"]).merged(&current);
        assert_eq!(
            next.keys().cloned().collect::<Vec<_>>(),
            vec!["t1".to_string(), "t2".to_string()]
        );
        // With no list of what exists nothing is dropped.
        assert_eq!(job(&[], &[]).merged(&current).len(), 2);
    }

    #[test]
    fn the_document_stays_small() {
        let current: BTreeMap<String, u64> = (0..MAX_ENTRIES as u64)
            .map(|n| (format!("t{n}"), n + 10))
            .collect();
        let next = job(&[("new", 1_000_000)], &[]).merged(&current);
        assert_eq!(next.len(), MAX_ENTRIES);
        assert!(next.contains_key("new"));
        // The oldest went.
        assert!(!next.contains_key("t0"));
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
