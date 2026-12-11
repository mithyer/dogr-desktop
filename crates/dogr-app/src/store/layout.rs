//! Shared fields of workspace.json, optimistic edits, and their durable per-core outbox.
//! The local store is the rendered view; a read from core never becomes an outgoing edit by itself.
//!
//! What travels (schema 2): the card fields of each workspace (title, parent, empty-parent folder, tab order), the
//! first-level order, the machine's own title and picture, and the titles of its terminals. Window sizes, splits, colours,
//! folding and the other per-window choices never do.

use super::{Data, MachineData, PaneData, SpaceData, Store, clean_alias};
use crate::groups::normalized_emoji;
use crate::identity::{belongs_to, machine_key, native_of, pane_key_in};
use crate::world_view::{MachineView, WorkspaceView};
use dogr_hc::feed::DOCUMENT;
use dogr_shell::commands::Terminals;
use dogr_shell::herdr::DocumentSnapshot;
use dogr_shell::{CallOptions, Document, ErrorKind, ScopedMachineId, World};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::time::Duration;

/// On-the-wire schema version, independent of the core's compare-and-set version. Version 2 added the machine's title and
/// picture and the terminal titles; a client that only knows version 1 refuses a version 2 document and leaves it alone.
const SCHEMA: u32 = 2;
/// The oldest schema this client still reads. A document of that age is read, kept as it is until the next write, and
/// then written as [`SCHEMA`] (it knows nothing of the fields added later, so this client's own values are offered).
const OLDEST: u32 = 1;
/// How long a terminal title stays in the document after the terminal is missing from a machine that lists terminals,
/// counted from the moment the title was given. It keeps a title that another client has just set for a terminal this
/// window's world has not listed yet from being pruned.
const PANE_GRACE_SECONDS: u64 = 3600;
/// Limit conflict retries in one background job; the outbox can retry later.
const ATTEMPTS: usize = 4;
/// A document call must not wait indefinitely for an SSH connection.
const TIMEOUT: Duration = Duration::from_secs(3);

/// The key under which a machine's unsent edits are kept in the saved file: the machine's own id (the core's persistent
/// id when it gives one), so a file written before the library keeps finding its outbox. The connection part is left out
/// because the window has only one connection and the old file never had it.
///
/// # Parameters
/// - `owner`: the machine that holds the document.
// TEST:store::layout::tests[the_outbox_is_kept_under_the_machines_own_id]
fn outbox_key(owner: &ScopedMachineId) -> String {
    owner.machine.as_str().to_owned()
}

/// Only the card fields intentionally shared with other Dogr clients.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Card {
    /// A custom title, not the Git branch or folder name.
    #[serde(skip_serializing_if = "Option::is_none")]
    alias: Option<String>,
    /// The parent card selected when making or opening a worktree.
    #[serde(skip_serializing_if = "Option::is_none")]
    parent: Option<String>,
    /// The folder of a retained parent with no terminal of its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    hollow: Option<String>,
    /// The mixed list of tab groups and worktrees under this card.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tabs: Vec<String>,
}

/// The shared title of one terminal.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PaneCard {
    /// The title the person gave the terminal.
    alias: String,
    /// Unix seconds when the title was given (0 when unknown); see [`PANE_GRACE_SECONDS`].
    #[serde(default)]
    at: u64,
}

/// One core session's machine layout; no window preferences travel here.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Layout {
    /// First-level card IDs in their saved order.
    order: Vec<String>,
    /// Shared values keyed by the same space ID used in terminal labels.
    cards: BTreeMap<String, Card>,
    /// The person's title for the machine itself (schema 2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    alias: Option<String>,
    /// The picture the machine wears, one of `groups::EMOJI` (schema 2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    emoji: Option<String>,
    /// Terminal titles by the core's own address of the terminal (`t7`), only for terminals of this machine (schema 2).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    panes: BTreeMap<String, PaneCard>,
}

/// The stored format, rejected rather than overwritten if a newer client changes its schema.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    /// Version of the Dogr layout format.
    schema: u32,
    /// The workspace layout, separate from core's transport version.
    layout: Layout,
}

/// One absolute field assignment. An explicit `None` clears a shared string.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
enum Edit {
    /// Replace the machine's first-level order.
    Order(Vec<String>),
    /// Set or reset one card's alias.
    Alias(String, Option<String>),
    /// Set or reset one child card's parent.
    Parent(String, Option<String>),
    /// Keep or release one empty parent card.
    Hollow(String, Option<String>),
    /// Replace the order inside one card.
    Tabs(String, Vec<String>),
    /// Set or reset the machine's own title.
    MachineAlias(Option<String>),
    /// Set or reset the machine's picture.
    Emoji(Option<String>),
    /// Set a terminal's title (by the core's address of the terminal) or remove it.
    Pane(String, Option<PaneCard>),
}

impl Edit {
    /// Identifies the one field affected by this edit, including its card ID, if any.
    fn key(&self) -> (u8, &str) {
        match self {
            Self::Order(_) => (0, ""),
            Self::Alias(id, _) => (1, id),
            Self::Parent(id, _) => (2, id),
            Self::Hollow(id, _) => (3, id),
            Self::Tabs(id, _) => (4, id),
            Self::MachineAlias(_) => (5, ""),
            Self::Emoji(_) => (6, ""),
            Self::Pane(native, _) => (7, native),
        }
    }
}

/// Locally committed edits not yet acknowledged by the owning core.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Outbox {
    /// Legacy local layout, offered only if nobody has set up the core document yet.
    seed: Vec<Edit>,
    /// New edits, replayed on the latest version whether or not a document already exists.
    edits: Vec<Edit>,
}

impl Outbox {
    /// Returns whether there is nothing waiting to be saved.
    fn is_empty(&self) -> bool {
        self.seed.is_empty() && self.edits.is_empty()
    }

    /// Keeps at most one outstanding assignment per field, even through a long disconnection.
    fn extend(&mut self, changes: Vec<Edit>) {
        for change in changes {
            self.edits.retain(|old| old.key() != change.key());
            self.edits.push(change);
        }
    }

    /// Adds edits only for fields that have no edit waiting, so a value this window offers again and again (or a newer
    /// choice of the person) is never replaced and the file is not rewritten without a reason.
    ///
    /// # Parameters
    /// - `offers`: absolute assignments of this window's own values.
    ///
    /// # Returns
    /// `true` when at least one was added.
    // TEST:store::layout::tests[a_version_one_document_keeps_the_local_titles_and_receives_them]
    fn offer(&mut self, offers: Vec<Edit>) -> bool {
        let mut added = false;
        for offer in offers {
            if self.edits.iter().any(|old| old.key() == offer.key()) {
                continue;
            }
            self.edits.push(offer);
            added = true;
        }
        added
    }

    /// Retires the sent assignments but leaves changes made while the background write was underway.
    // TEST:store::layout::tests[acknowledgement_does_not_drop_a_newer_edit]
    fn acknowledge(&mut self, sent: &Self) {
        self.seed.clear();
        self.edits.retain(|edit| !sent.edits.contains(edit));
    }

    /// Applies a migration seed only to an uninitialized document; explicit edits always apply.
    fn apply(&self, layout: &mut Layout, version: u64) {
        if version == 0 {
            layout.apply(&self.seed);
        }
        layout.apply(&self.edits);
    }
}

/// The values last shown for one tracked machine key, not serialized.
#[derive(Debug)]
pub(super) struct Tracking {
    /// The machine whose core holds the document (its id is stable; a new core under an old name is another machine).
    owner: ScopedMachineId,
    /// Latest accepted version; older worlds may still be queued in the UI.
    version: Option<u64>,
    /// The projection last installed or recorded as an edit.
    shown: Layout,
    /// Whether the owning core answered with a readable, supported document.
    ready: bool,
}

/// One background write to a core session.
#[derive(Clone, Debug)]
pub(crate) struct Job {
    /// The machine whose document owns this layout.
    pub(crate) owner: ScopedMachineId,
    /// Exactly which outstanding edits this write can acknowledge.
    sent: Outbox,
}

/// Distinguishes a version race (retry now) from a failed write (keep the edit queued).
enum WriteFailure {
    /// Another client changed the document after our read.
    Conflict,
    /// A transport or document error that is not a version race.
    Unavailable,
}

impl Job {
    /// Reads and merges a fresh document before each write; unrelated concurrent fields are preserved.
    ///
    /// # Parameters
    /// - `terminals`: the handle of the connection through which the owning core is reachable.
    ///
    /// # Returns
    /// The saved or already-current document, or `None` if the outbox should stay pending (also for a backend that keeps
    /// no documents).
    // TEST:store::layout::tests[conflict_retries_merge_unrelated_fields]
    pub(crate) fn save(&self, terminals: &dyn Terminals) -> Option<Document> {
        let on = Some(self.owner.machine.as_str());
        self.merge_save(
            || {
                terminals
                    .document(on, DOCUMENT, CallOptions::with_timeout(TIMEOUT))
                    .ok()
            },
            |version, value| {
                // A write whose reply cannot be read may have been applied; the next attempt reads the document again
                // before it writes (the loop above), so nothing is written on top of a guess.
                terminals
                    .document_set(
                        on,
                        DOCUMENT,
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
            let (current, _) = Layout::decode(&doc)?;
            let mut next = current.clone();
            self.sent.apply(&mut next, doc.version);
            if next == current {
                return Some(doc);
            }
            let value = serde_json::to_value(Wire {
                schema: SCHEMA,
                layout: next,
            })
            .ok()?;
            match write(doc.version, value) {
                Err(WriteFailure::Conflict) => continue,
                result => return result.ok(),
            }
        }
        None
    }
}

impl Layout {
    /// Projects only shared fields out of the on-device settings of one machine.
    ///
    /// # Parameters
    /// - `data`: the whole local file (the terminal titles are kept apart from the machines).
    /// - `key`: the machine's key.
    // TEST:store::layout::tests[local_fields_never_enter_the_document]
    fn from_data(data: &Data, key: &str) -> Self {
        let machine = data.machines.get(key);
        let cards = machine
            .map(|machine| {
                machine
                    .spaces
                    .iter()
                    .filter_map(|(id, space)| {
                        let card = Card {
                            alias: space.alias.clone(),
                            parent: space.parent.clone(),
                            hollow: space.hollow.clone(),
                            tabs: space.tab_order.clone(),
                        };
                        (card != Card::default()).then(|| (id.clone(), card))
                    })
                    .collect()
            })
            .unwrap_or_default();
        // A title of a terminal is shared under the core's own address of it, so another window of the same core finds it.
        let panes = data
            .panes
            .iter()
            .filter_map(|(pane, kept)| {
                let native = native_of(pane, key)?;
                let alias = clean_alias(kept.alias.as_deref()?)?;
                Some((
                    native,
                    PaneCard {
                        alias,
                        at: kept.named,
                    },
                ))
            })
            .collect();
        Self {
            order: machine.map(|m| m.space_order.clone()).unwrap_or_default(),
            cards,
            alias: machine
                .and_then(|m| m.alias.as_deref())
                .and_then(clean_alias),
            emoji: machine
                .and_then(|m| m.emoji.as_deref())
                .and_then(normalized_emoji)
                .map(str::to_owned),
            panes,
        }
    }

    /// The layout as this window can show it: titles trimmed and cut, a picture this window does not know dropped. The
    /// document itself keeps what it holds (a newer client may know more pictures), so this form is only for comparing
    /// with the local file and for installing, never for writing.
    // TEST:store::layout::tests[a_title_or_picture_this_window_cannot_show_stays_in_the_document]
    fn sanitized(&self) -> Self {
        let mut out = self.clone();
        out.alias = self.alias.as_deref().and_then(clean_alias);
        out.emoji = self
            .emoji
            .as_deref()
            .and_then(normalized_emoji)
            .map(str::to_owned);
        out.panes = self
            .panes
            .iter()
            .filter_map(|(native, card)| {
                let alias = clean_alias(&card.alias)?;
                Some((native.clone(), PaneCard { alias, at: card.at }))
            })
            .collect();
        out
    }

    /// Validates an existing document, distinguishing a real version zero from malformed data.
    ///
    /// # Parameters
    /// - `doc`: what the core holds.
    ///
    /// # Returns
    /// The layout and whether the document is of an older schema than [`SCHEMA`] (so its missing fields mean "not known"
    /// and not "empty"); `None` for malformed data and for a schema this client does not know.
    // TEST:store::layout::tests[a_version_one_document_keeps_the_local_titles_and_receives_them, unknown_formats_are_not_overwritten]
    fn decode(doc: &Document) -> Option<(Self, bool)> {
        if doc.version == 0 && doc.value.is_null() {
            return Some((Self::default(), false));
        }
        let wire: Wire = serde_json::from_value(doc.value.clone()).ok()?;
        (doc.version != 0 && (OLDEST..=SCHEMA).contains(&wire.schema))
            .then_some((wire.layout, wire.schema < SCHEMA))
    }

    /// Returns the individual fields changed since the previous projection, including deletions.
    fn changes(&self, previous: &Self) -> Vec<Edit> {
        let mut edits = Vec::new();
        if self.order != previous.order {
            edits.push(Edit::Order(self.order.clone()));
        }
        if self.alias != previous.alias {
            edits.push(Edit::MachineAlias(self.alias.clone()));
        }
        if self.emoji != previous.emoji {
            edits.push(Edit::Emoji(self.emoji.clone()));
        }
        let natives: HashSet<_> = self.panes.keys().chain(previous.panes.keys()).collect();
        for native in natives {
            let (new, old) = (self.panes.get(native), previous.panes.get(native));
            if new != old {
                edits.push(Edit::Pane(native.clone(), new.cloned()));
            }
        }
        let ids: HashSet<_> = self.cards.keys().chain(previous.cards.keys()).collect();
        let blank = Card::default();
        for id in ids {
            let (new, old) = (
                self.cards.get(id).unwrap_or(&blank),
                previous.cards.get(id).unwrap_or(&blank),
            );
            if new.alias != old.alias {
                edits.push(Edit::Alias(id.clone(), new.alias.clone()));
            }
            if new.parent != old.parent {
                edits.push(Edit::Parent(id.clone(), new.parent.clone()));
            }
            if new.hollow != old.hollow {
                edits.push(Edit::Hollow(id.clone(), new.hollow.clone()));
            }
            if new.tabs != old.tabs {
                edits.push(Edit::Tabs(id.clone(), new.tabs.clone()));
            }
        }
        edits
    }

    /// Applies absolute assignments to the latest layout and removes empty records.
    fn apply(&mut self, edits: &[Edit]) {
        for edit in edits {
            match edit {
                Edit::Order(order) => self.order.clone_from(order),
                Edit::MachineAlias(value) => self.alias.clone_from(value),
                Edit::Emoji(value) => self.emoji.clone_from(value),
                Edit::Pane(native, Some(card)) => {
                    self.panes.insert(native.clone(), card.clone());
                }
                Edit::Pane(native, None) => {
                    self.panes.remove(native);
                }
                Edit::Alias(id, value) => self
                    .cards
                    .entry(id.clone())
                    .or_default()
                    .alias
                    .clone_from(value),
                Edit::Parent(id, value) => self
                    .cards
                    .entry(id.clone())
                    .or_default()
                    .parent
                    .clone_from(value),
                Edit::Hollow(id, value) => self
                    .cards
                    .entry(id.clone())
                    .or_default()
                    .hollow
                    .clone_from(value),
                Edit::Tabs(id, value) => self
                    .cards
                    .entry(id.clone())
                    .or_default()
                    .tabs
                    .clone_from(value),
            }
        }
        self.cards.retain(|_, card| *card != Card::default());
    }

    /// Filters the migration snapshot to spaces that can be tied to this session by their live IDs.
    /// A remembered empty parent qualifies if a live descendant names it.
    /// Terminal titles qualify only for terminals that are alive on the machine now.
    ///
    /// # Parameters
    /// - `alive`: the live space ids of the machine.
    /// - `panes`: the core's addresses of the machine's live terminals.
    /// - `machine`: the machine's local settings, if any.
    // TEST:store::layout::tests[legacy_hollow_folder_does_not_export_an_override, migration_waits_for_live_ids_and_includes_the_empty_parent]
    fn migration(
        mut self,
        alive: &HashSet<&str>,
        panes: &HashSet<&str>,
        machine: Option<&MachineData>,
    ) -> Self {
        self.panes
            .retain(|native, _| panes.contains(native.as_str()));
        // Older builds made the marker from the displayed card. If that path matches a private override,
        // it cannot be trusted as the main checkout's real folder.
        if let Some(machine) = machine {
            for (id, card) in &mut self.cards {
                if let Some(folder) = machine
                    .spaces
                    .get(id)
                    .and_then(|space| space.folder.as_ref())
                    && card.hollow.as_ref() == Some(folder)
                {
                    card.hollow = None;
                }
            }
        }
        let mut keep: HashSet<String> = alive.iter().map(|id| (*id).to_owned()).collect();
        for id in alive {
            let mut id = *id;
            while let Some(parent) = self.cards.get(id).and_then(|card| card.parent.as_deref()) {
                if !keep.insert(parent.to_owned()) {
                    break;
                }
                id = parent;
            }
        }
        self.order.retain(|id| keep.contains(id.as_str()));
        self.cards.retain(|id, _| keep.contains(id.as_str()));
        self
    }

    /// Installs shared fields only; merges into the existing machine entry without clearing private state.
    ///
    /// # Parameters
    /// - `data`: the whole local file.
    /// - `key`: the machine's key.
    /// - `now`: Unix seconds for newly cached entries.
    // TEST:store::layout::tests[local_fields_never_enter_the_document]
    fn install(&self, data: &mut Data, key: &str, now: u64) {
        // The titles of this machine's terminals are replaced as a whole: the document is their authority. What the
        // window knew of a terminal besides its title (when it was last seen) stays.
        let seen: BTreeMap<String, u64> = data
            .panes
            .iter()
            .filter(|(pane, _)| belongs_to(pane, key))
            .map(|(pane, kept)| (pane.clone(), kept.seen))
            .collect();
        data.panes.retain(|pane, _| !belongs_to(pane, key));
        for (native, card) in &self.panes {
            let pane = pane_key_in(key, native);
            let kept = seen.get(&pane).copied().unwrap_or(now);
            data.panes.insert(
                pane,
                PaneData {
                    alias: Some(card.alias.clone()),
                    seen: kept,
                    named: card.at,
                },
            );
        }
        let machine = data.machines.entry(key.to_owned()).or_default();
        machine.alias.clone_from(&self.alias);
        machine.emoji.clone_from(&self.emoji);
        machine.space_order.clone_from(&self.order);
        for id in self.cards.keys() {
            machine
                .spaces
                .entry(id.clone())
                .or_insert_with(|| SpaceData {
                    seen: now,
                    ..SpaceData::default()
                });
        }
        for (id, space) in &mut machine.spaces {
            let card = self.cards.get(id).cloned().unwrap_or_default();
            space.alias = card.alias;
            space.parent = card.parent;
            space.hollow = card.hollow;
            space.tab_order = card.tabs;
        }
    }
}

/// The core's addresses of the terminals a machine lists now: those in its spaces and the floating ones.
///
/// # Parameters
/// - `world`: what the watch last delivered.
/// - `owner`: the machine.
///
/// # Returns
/// The addresses; empty when the machine lists no terminal (not connected yet, or really none), in which case nothing
/// may be concluded about a terminal being gone.
// TEST:store::layout::tests[a_title_of_a_missing_terminal_is_pruned_after_its_grace_period]
fn live_panes<'a>(world: &'a World, owner: &ScopedMachineId) -> HashSet<&'a str> {
    world
        .machines
        .iter()
        .filter(|machine| machine.id == *owner)
        .flat_map(|machine| {
            machine
                .panes()
                .chain(machine.unplaced.iter())
                .map(|pane| pane.id.0.native.as_str())
        })
        .collect()
}

impl Store {
    /// Stops tracking a removed route without interpreting the local cache eviction as a shared deletion.
    // TEST:store::layout::tests[forgetting_a_route_does_not_clear_the_remote_layout]
    pub(super) fn forget_layout_route(&mut self, key: &str) {
        self.capture_layouts();
        self.layout_tracking.remove(key);
    }

    /// Records completed local edits relative to the last projection, not relative to potentially stale core data.
    pub(crate) fn capture_layouts(&mut self) {
        for (key, track) in &mut self.layout_tracking {
            let next = Layout::from_data(&self.data, key);
            let edits = next.changes(&track.shown);
            if !edits.is_empty() {
                self.data
                    .layout_outbox
                    .entry(outbox_key(&track.owner))
                    .or_default()
                    .extend(edits);
                track.shown = next;
                self.dirty = true;
            }
        }
    }

    /// Uses the latest readable layout for each machine, preserving unfinished local edits over it.
    ///
    /// # Parameters
    /// - `world`: the machines and their terminals (which space ids are alive on each).
    /// - `documents`: the owning cores' documents from the same watch; an entry with no document is a core that cannot
    ///   be read now, never an empty one.
    /// - `now`: Unix seconds for newly cached entries.
    // TEST:store::layout::tests[reconnect_preserves_pending_fields, migration_waits_for_live_ids_and_includes_the_empty_parent, unknown_formats_are_not_overwritten, a_new_core_gets_its_own_outbox_and_tracking, machine_title_picture_and_terminal_titles_round_trip_through_the_document, a_version_one_document_keeps_the_local_titles_and_receives_them, an_older_document_waits_for_the_terminals, a_new_document_is_seeded_with_the_titles_of_live_terminals, a_title_of_a_missing_terminal_is_pruned_after_its_grace_period, a_title_or_picture_this_window_cannot_show_stays_in_the_document]
    pub(crate) fn receive_layouts(
        &mut self,
        world: &World,
        documents: &DocumentSnapshot,
        now: u64,
    ) {
        self.capture_layouts();
        let entries: Vec<_> = documents
            .entries
            .iter()
            .filter(|entry| entry.name == DOCUMENT)
            .map(|entry| (machine_key(&entry.machine), entry))
            .collect();
        self.layout_tracking
            .retain(|key, _| entries.iter().any(|(entry_key, _)| entry_key == key));
        for (key, entry) in entries {
            let local = Layout::from_data(&self.data, &key);
            let track = self
                .layout_tracking
                .entry(key.clone())
                .or_insert_with(|| Tracking {
                    owner: entry.machine.clone(),
                    version: None,
                    shown: local.clone(),
                    ready: false,
                });
            // The key holds the machine's id, so the same key is the same core; a core that took an old name has another id
            // and so another key, tracking and outbox.
            track.owner = entry.machine.clone();
            let Some(doc) = &entry.document else {
                track.ready = false;
                continue;
            };
            if track.version.is_some_and(|v| v > doc.version) {
                continue;
            }
            let Some((mut layout, legacy)) = Layout::decode(doc) else {
                track.ready = false;
                continue;
            };
            track.ready = true;
            let outbox_at = outbox_key(&entry.machine);
            let live = live_panes(world, &entry.machine);
            // A document of an older schema knows nothing of the machine's title and picture or of the terminal titles. They
            // are not empty there, they are not known: this window's own values stay (shown as they are) and are offered to
            // the document, whose next write is then of the current schema. Without terminals listed yet the titles of
            // terminals cannot be told from stale ones, so nothing is decided (and nothing is written) until they are.
            if legacy && live.is_empty() && !local.panes.is_empty() {
                track.ready = false;
                continue;
            }
            if track.version.is_none() && doc.version == 0 {
                let alive: HashSet<&str> = world
                    .machines
                    .iter()
                    .filter(|machine| machine.id == entry.machine)
                    .flat_map(|machine| machine.workspaces.iter().map(|space| space.space_id()))
                    .collect();
                // A newly connected remote can report its document before it mirrors any terminals.
                // Wait for actual IDs before deciding which old on-device records belong to this core. Nothing is
                // written meanwhile: an edit made now would start the document and the old records would never be offered.
                if alive.is_empty() {
                    track.ready = false;
                    continue;
                }
                let seed = local
                    .clone()
                    .migration(&alive, &live, self.data.machines.get(&key))
                    .changes(&Layout::default());
                if !seed.is_empty() {
                    let outbox = self
                        .data
                        .layout_outbox
                        .entry(outbox_at.clone())
                        .or_default();
                    if outbox.seed.is_empty() {
                        outbox.seed = seed;
                        self.dirty = true;
                    }
                }
            }
            if legacy {
                layout.alias.clone_from(&local.alias);
                layout.emoji.clone_from(&local.emoji);
                layout.panes.clone_from(&local.panes);
                let mut own = Layout {
                    alias: local.alias.clone(),
                    emoji: local.emoji.clone(),
                    panes: local.panes.clone(),
                    ..Layout::default()
                };
                own.panes.retain(|native, _| live.contains(native.as_str()));
                let offers = own.changes(&Layout::default());
                if !offers.is_empty()
                    && self
                        .data
                        .layout_outbox
                        .entry(outbox_at.clone())
                        .or_default()
                        .offer(offers)
                {
                    self.dirty = true;
                }
            }
            track.version = Some(doc.version);
            if let Some(outbox) = self.data.layout_outbox.get_mut(&outbox_at) {
                if doc.version != 0 && !outbox.seed.is_empty() {
                    outbox.seed.clear();
                    self.dirty = true;
                }
                outbox.apply(&mut layout, doc.version);
            }
            // Titles of terminals that are gone are removed from the document (by this edit, which every window may make):
            // only when the machine lists terminals at all, and not before the grace period of the title is over.
            if !live.is_empty() {
                let gone: Vec<Edit> = layout
                    .panes
                    .iter()
                    .filter(|(native, card)| {
                        !live.contains(native.as_str())
                            && now.saturating_sub(card.at) > PANE_GRACE_SECONDS
                    })
                    .map(|(native, _)| Edit::Pane(native.clone(), None))
                    .collect();
                if !gone.is_empty() {
                    layout.apply(&gone);
                    self.data
                        .layout_outbox
                        .entry(outbox_at.clone())
                        .or_default()
                        .extend(gone);
                    self.dirty = true;
                }
            }
            // Compared and remembered in the form the window can show, so a title cut to the limit or a picture it does
            // not know never turns into an edit that would write the cut form over the full one.
            let shown = layout.sanitized();
            if shown != local {
                shown.install(&mut self.data, &key, now);
                self.dirty = true;
            }
            track.shown = shown;
        }
    }

    /// Returns the pending writes to cores with a successfully read Dogr document.
    pub(crate) fn layout_jobs(&self) -> Vec<Job> {
        self.layout_tracking
            .values()
            .filter_map(|track| {
                let sent = self.data.layout_outbox.get(&outbox_key(&track.owner))?;
                (track.ready && !sent.is_empty()).then(|| Job {
                    owner: track.owner.clone(),
                    sent: sent.clone(),
                })
            })
            .collect()
    }

    /// Acknowledges only the sent fields and blocks stale watch values from rolling the view back.
    ///
    /// # Parameters
    /// - `job`: the acknowledged write.
    /// - `doc`: the saved or already-current document from its core.
    pub(crate) fn acknowledge_layout(&mut self, job: &Job, doc: &Document) {
        self.capture_layouts();
        if let Some(outbox) = self.data.layout_outbox.get_mut(&outbox_key(&job.owner)) {
            outbox.acknowledge(&job.sent);
            if outbox.is_empty() {
                self.data.layout_outbox.remove(&outbox_key(&job.owner));
            }
            self.dirty = true;
        }
        for track in self
            .layout_tracking
            .values_mut()
            .filter(|track| track.owner == job.owner)
        {
            track.version = Some(track.version.unwrap_or_default().max(doc.version));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing as t;
    use dogr_shell::herdr::WatchedDocument;
    use serde_json::{Value, json};

    /// Packs a layout the way core stores it.
    fn document(version: u64, order: &[&str], cards: Value) -> Document {
        let value = if version == 0 {
            Value::Null
        } else {
            json!({"schema": SCHEMA, "layout": {"order": order, "cards": cards}})
        };
        Document { version, value }
    }

    /// The key a machine with the core id `id` has in the saved file (the fixture names a machine after its id).
    fn key(id: &str) -> String {
        t::machine_key(id)
    }

    /// A machine whose core has the stable id `id`, a set of live space IDs, and a document read result.
    fn world(id: &str, doc: Option<Document>, alive: &[&str]) -> (World, DocumentSnapshot) {
        let machine = t::machine(
            id,
            alive
                .iter()
                .map(|space| t::space(space, "/scratch", Vec::new()))
                .collect(),
        );
        let documents = DocumentSnapshot {
            epoch: 1,
            seq: 1,
            entries: vec![WatchedDocument {
                machine: machine.id.clone(),
                name: DOCUMENT.to_owned(),
                document: doc,
            }],
        };
        (t::world(vec![machine]), documents)
    }

    /// Feeds the store one watch step.
    fn receive(store: &mut Store, step: &(World, DocumentSnapshot), now: u64) {
        store.receive_layouts(&step.0, &step.1, now);
    }

    /// A newer unrelated edit survives a stale-version rejection on the first write.
    #[test]
    fn conflict_retries_merge_unrelated_fields() {
        let mut store = Store::default();
        receive(
            &mut store,
            &world(
                "owner",
                Some(document(1, &["a", "b"], json!({}))),
                &["a", "b"],
            ),
            1,
        );
        store.set_space_alias(&key("owner"), "a", "new title", 2);
        store.capture_layouts();
        let job = store.layout_jobs().pop().unwrap();
        let reads = [
            document(1, &["a", "b"], json!({})),
            document(
                2,
                &["b", "a"],
                json!({"a": {"tabs": ["tab:two", "tab:one"]}}),
            ),
        ];
        let mut reads = reads.into_iter();
        let saved = job
            .merge_save(
                || reads.next(),
                |version, value| {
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
        assert_eq!(saved.version, 3);
        assert_eq!(saved.value["layout"]["order"], json!(["b", "a"]));
        assert_eq!(
            saved.value["layout"]["cards"]["a"],
            json!({"alias": "new title", "tabs": ["tab:two", "tab:one"]})
        );
    }

    /// A field edited again while the first write is running remains pending, while stale reads are ignored.
    #[test]
    fn acknowledgement_does_not_drop_a_newer_edit() {
        let mut store = Store::default();
        let initial = world("owner", Some(document(1, &[], json!({}))), &["a"]);
        receive(&mut store, &initial, 1);
        store.set_space_alias(&key("owner"), "a", "first", 2);
        store.capture_layouts();
        let job = store.layout_jobs().pop().unwrap();
        store.set_space_alias(&key("owner"), "a", "second", 3);
        store.acknowledge_layout(&job, &document(2, &[], json!({"a": {"alias": "first"}})));
        receive(&mut store, &initial, 4);
        let next = store.layout_jobs().pop().unwrap();
        assert_eq!(
            next.sent.edits,
            [Edit::Alias("a".into(), Some("second".into()))]
        );
        assert_eq!(
            store.data.machines[&key("owner")].spaces["a"]
                .alias
                .as_deref(),
            Some("second")
        );
    }

    /// Cached edits are durable and replay over the owning core's new order on reconnect, including explicit clears.
    #[test]
    fn reconnect_preserves_pending_fields() {
        let mut store = Store::default();
        receive(
            &mut store,
            &world(
                "owner",
                Some(document(1, &["a", "b"], json!({"a": {"alias": "old"}}))),
                &["a", "b"],
            ),
            1,
        );
        receive(&mut store, &world("owner", None, &[]), 2);
        store.set_space_alias(&key("owner"), "a", "", 3);
        store.capture_layouts();
        assert!(store.layout_jobs().is_empty());
        let data = serde_json::from_value(serde_json::to_value(store.data).unwrap()).unwrap();
        let mut reopened = Store {
            data,
            ..Store::default()
        };
        receive(
            &mut reopened,
            &world(
                "owner",
                Some(document(2, &["b", "a"], json!({"a": {"alias": "remote"}}))),
                &["a", "b"],
            ),
            4,
        );
        let machine = &reopened.data.machines[&key("owner")];
        assert_eq!(machine.space_order, ["b", "a"]);
        assert_eq!(machine.spaces["a"].alias, None);
        assert_eq!(
            reopened.layout_jobs().pop().unwrap().sent.edits,
            [Edit::Alias("a".into(), None)]
        );
    }

    /// A blank first remote world does not discard its legacy layout; unrelated dead records are not uploaded.
    #[test]
    fn migration_waits_for_live_ids_and_includes_the_empty_parent() {
        let mut store = Store::default();
        store.set_parent(&key("owner"), "child", "parent", 1);
        store.set_hollow(&key("owner"), "parent", Some("/scratch/main"), 1);
        store.set_space_alias(&key("owner"), "dead", "not this core", 1);
        let empty = document(0, &[], Value::Null);
        receive(&mut store, &world("owner", Some(empty.clone()), &[]), 2);
        assert!(store.layout_jobs().is_empty());
        receive(&mut store, &world("owner", Some(empty), &["child"]), 3);
        let seed = store.layout_jobs().pop().unwrap().sent.seed;
        assert!(seed.contains(&Edit::Parent("child".into(), Some("parent".into()))));
        assert!(seed.contains(&Edit::Hollow("parent".into(), Some("/scratch/main".into()))));
        assert_eq!(seed.len(), 2);
        // Another client won the initialization: its document replaces the seed, without echoing it back.
        receive(
            &mut store,
            &world(
                "owner",
                Some(document(1, &[], json!({"child": {"alias": "winner"}}))),
                &["child"],
            ),
            4,
        );
        assert!(store.layout_jobs().is_empty());
        assert_eq!(
            store.data.machines[&key("owner")].spaces["child"]
                .alias
                .as_deref(),
            Some("winner")
        );
    }

    /// A document in a future format leaves local edits alone and is not written back in an older format.
    #[test]
    fn unknown_formats_are_not_overwritten() {
        let mut store = Store::default();
        let future = Document {
            version: 1,
            value: json!({"schema": SCHEMA + 1, "layout": {"order": [], "cards": {}}}),
        };
        receive(&mut store, &world("owner", Some(future), &["a"]), 1);
        store.set_space_alias(&key("owner"), "a", "local", 2);
        store.capture_layouts();
        assert!(store.layout_jobs().is_empty());
        assert_eq!(
            store.data.layout_outbox["owner"].edits,
            [Edit::Alias("a".into(), Some("local".into()))]
        );
    }

    /// A new core under an old name has another id, so it gets its own tracking and outbox: edits queued for the old
    /// core cannot be written into it.
    #[test]
    fn a_new_core_gets_its_own_outbox_and_tracking() {
        let mut store = Store::default();
        receive(
            &mut store,
            &world("old", Some(document(1, &[], json!({}))), &["a"]),
            1,
        );
        store.set_space_alias(&key("old"), "a", "old session's title", 2);
        receive(
            &mut store,
            &world("new", Some(document(0, &[], Value::Null)), &["b"]),
            3,
        );
        assert!(store.layout_jobs().is_empty());
        assert_eq!(store.data.layout_outbox["old"].edits.len(), 1);
        assert!(!store.layout_tracking.contains_key(&key("old")));
        assert!(store.layout_tracking.contains_key(&key("new")));
    }

    /// The outbox is kept under the machine's own id, the text a file written before the library already uses.
    #[test]
    fn the_outbox_is_kept_under_the_machines_own_id() {
        assert_eq!(outbox_key(&t::machine_id("2f6c9a")), "2f6c9a");
    }

    /// A legacy empty card may have recorded the private display folder, which cannot be uploaded.
    #[test]
    fn legacy_hollow_folder_does_not_export_an_override() {
        let mut store = Store::default();
        store.set_parent(&key("owner"), "child", "parent", 1);
        store.set_hollow(&key("owner"), "parent", Some("/private"), 1);
        store
            .data
            .machines
            .get_mut(&key("owner"))
            .unwrap()
            .spaces
            .get_mut("parent")
            .unwrap()
            .folder = Some("/private".into());
        receive(
            &mut store,
            &world("owner", Some(document(0, &[], Value::Null)), &["child"]),
            2,
        );
        assert_eq!(
            store.layout_jobs().pop().unwrap().sent.seed,
            [Edit::Parent("child".into(), Some("parent".into()))]
        );
    }

    /// Removing a machine from one client is not a request to erase its shared fields for everyone.
    #[test]
    fn forgetting_a_route_does_not_clear_the_remote_layout() {
        let mut store = Store::default();
        let snapshot = world(
            "owner",
            Some(document(1, &["a"], json!({"a": {"alias": "shared"}}))),
            &["a"],
        );
        receive(&mut store, &snapshot, 1);
        store.forget_machine(&key("owner"));
        store.capture_layouts();
        assert!(store.data.layout_outbox.is_empty());
        receive(&mut store, &snapshot, 2);
        assert_eq!(
            store.data.machines[&key("owner")].spaces["a"]
                .alias
                .as_deref(),
            Some("shared")
        );
    }

    /// Private folder overrides, colours, folding, and last panes never appear in a core document.
    #[test]
    fn local_fields_never_enter_the_document() {
        let mut data = Store::default().data;
        let mut machine = MachineData {
            mode: super::super::Mode::Urgency,
            ..MachineData::default()
        };
        machine.spaces.insert(
            "a".into(),
            SpaceData {
                alias: Some("title".into()),
                folder: Some("/private/override".into()),
                colour: Some(2),
                last_pane: Some("t7".into()),
                base: Some("private".into()),
                ..SpaceData::default()
            },
        );
        data.machines.insert("m".into(), machine);
        let shared = Layout::from_data(&data, "m");
        assert_eq!(
            serde_json::to_value(shared).unwrap(),
            json!({"order": [], "cards": {"a": {"alias": "title"}}})
        );
        Layout::default().install(&mut data, "m", 4);
        let machine = &data.machines["m"];
        assert_eq!(machine.spaces["a"].alias, None);
        assert_eq!(
            machine.spaces["a"].folder.as_deref(),
            Some("/private/override")
        );
        assert_eq!(machine.spaces["a"].last_pane.as_deref(), Some("t7"));
        // What is local to the window stays, what the document owns is replaced.
        assert_eq!(machine.mode, super::super::Mode::Urgency);
    }

    /// A document of a given schema, as another client would have written it.
    fn document_of(version: u64, schema: u32, layout: Value) -> Document {
        Document {
            version,
            value: json!({"schema": schema, "layout": layout}),
        }
    }

    /// A machine whose core has the stable id `id` and one space `a` with one tab that holds the terminals `panes`
    /// (none: no tab at all, a machine that lists no terminal), and a document read result.
    fn world_with_panes(
        id: &str,
        doc: Option<Document>,
        panes: &[&str],
    ) -> (World, DocumentSnapshot) {
        let tabs = if panes.is_empty() {
            Vec::new()
        } else {
            vec![t::tab(
                "tab",
                panes
                    .iter()
                    .map(|native| {
                        t::pane(
                            id,
                            native,
                            "shell",
                            dogr_hc::facts::AgentStatus::Idle,
                            "/scratch",
                        )
                    })
                    .collect(),
            )]
        };
        let machine = t::machine(id, vec![t::space("a", "/scratch", tabs)]);
        let documents = DocumentSnapshot {
            epoch: 1,
            seq: 1,
            entries: vec![WatchedDocument {
                machine: machine.id.clone(),
                name: DOCUMENT.to_owned(),
                document: doc,
            }],
        };
        (t::world(vec![machine]), documents)
    }

    /// What a window that wrote the machine's title, picture and a terminal title leaves in the document, and what another
    /// window of the same core shows from it.
    #[test]
    fn machine_title_picture_and_terminal_titles_round_trip_through_the_document() {
        let (owner, pane) = (key("owner"), t::pane_key("owner", "t7"));
        let start = world_with_panes("owner", Some(document(1, &["a"], json!({}))), &["t7", "t8"]);
        let mut first = Store::default();
        receive(&mut first, &start, 1);
        first.set_machine_alias(&owner, "  Studio  ");
        first.set_emoji(&owner, Some(crate::groups::EMOJI[1]));
        first.set_pane_alias(&pane, "build", 50);
        first.capture_layouts();
        let job = first.layout_jobs().pop().unwrap();
        let saved = job
            .merge_save(
                || Some(document(1, &["a"], json!({}))),
                |version, value| {
                    Ok(Document {
                        version: version + 1,
                        value,
                    })
                },
            )
            .unwrap();
        assert_eq!(saved.value["schema"], json!(2));
        assert_eq!(
            saved.value["layout"]["alias"],
            json!("Studio"),
            "the title is trimmed"
        );
        assert_eq!(
            saved.value["layout"]["emoji"],
            json!(crate::groups::EMOJI[1])
        );
        assert_eq!(
            saved.value["layout"]["panes"],
            json!({"t7": {"alias": "build", "at": 50}})
        );
        // Another window of the same core shows all three from the document.
        let mut second = Store::default();
        receive(
            &mut second,
            &world_with_panes("owner", Some(saved), &["t7", "t8"]),
            60,
        );
        assert_eq!(second.machine_alias(&owner), Some("Studio"));
        assert_eq!(second.emoji(&owner), Some(crate::groups::EMOJI[1]));
        assert_eq!(second.pane_alias(&pane), Some("build"));
        assert_eq!(second.pane_alias(&t::pane_key("owner", "t8")), None);
        // Nothing of it is an edit of the second window.
        second.capture_layouts();
        assert!(second.layout_jobs().is_empty());
    }

    /// A document of schema 1 does not know these fields, so it must not wipe the window's own values; they are offered
    /// to it (live terminals only) and the next write makes it a schema 2 document.
    #[test]
    fn a_version_one_document_keeps_the_local_titles_and_receives_them() {
        let (owner, live, gone) = (
            key("owner"),
            t::pane_key("owner", "t7"),
            t::pane_key("owner", "t9"),
        );
        let mut store = Store::default();
        store.set_machine_alias(&owner, "Studio");
        store.set_emoji(&owner, Some(crate::groups::EMOJI[0]));
        store.set_pane_alias(&live, "build", 100);
        store.set_pane_alias(&gone, "old", 100);
        let older = document_of(1, 1, json!({"order": ["a"], "cards": {}}));
        let step = world_with_panes("owner", Some(older.clone()), &["t7"]);
        receive(&mut store, &step, 200);
        assert_eq!(store.machine_alias(&owner), Some("Studio"));
        assert_eq!(store.pane_alias(&live), Some("build"));
        let job = store.layout_jobs().pop().unwrap();
        assert!(
            job.sent
                .edits
                .contains(&Edit::MachineAlias(Some("Studio".into())))
        );
        assert!(job.sent.edits.contains(&Edit::Pane(
            "t7".into(),
            Some(PaneCard {
                alias: "build".into(),
                at: 100
            })
        )));
        assert!(
            !job.sent
                .edits
                .iter()
                .any(|edit| matches!(edit, Edit::Pane(native, _) if native == "t9")),
            "a terminal that is not alive is not offered"
        );
        // Receiving the same document again neither queues the offers twice nor changes them.
        let before = job.sent.edits.len();
        receive(&mut store, &step, 201);
        assert_eq!(store.layout_jobs().pop().unwrap().sent.edits.len(), before);
        // The write is of the current schema and holds the offers.
        let saved = job
            .merge_save(
                || Some(older.clone()),
                |version, value| {
                    Ok(Document {
                        version: version + 1,
                        value,
                    })
                },
            )
            .unwrap();
        assert_eq!(saved.value["schema"], json!(SCHEMA));
        assert_eq!(saved.value["layout"]["alias"], json!("Studio"));
        assert_eq!(
            saved.value["layout"]["panes"]["t7"]["alias"],
            json!("build")
        );
        // After the acknowledgement the document is the authority: the title of the dead terminal is gone from the window.
        store.acknowledge_layout(&job, &saved);
        receive(
            &mut store,
            &world_with_panes("owner", Some(saved), &["t7"]),
            300,
        );
        assert_eq!(store.pane_alias(&live), Some("build"));
        assert_eq!(store.pane_alias(&gone), None);
        assert!(store.layout_jobs().is_empty());
    }

    /// While a schema 1 document is seen and the machine lists no terminal, nothing is decided and nothing is written:
    /// the titles of terminals that are alive but not listed yet would be lost.
    #[test]
    fn an_older_document_waits_for_the_terminals() {
        let (owner, pane) = (key("owner"), t::pane_key("owner", "t7"));
        let mut store = Store::default();
        store.set_pane_alias(&pane, "build", 100);
        let older = document_of(1, 1, json!({"order": [], "cards": {}}));
        receive(
            &mut store,
            &world_with_panes("owner", Some(older.clone()), &[]),
            200,
        );
        store.set_machine_alias(&owner, "Studio");
        store.capture_layouts();
        assert!(store.layout_jobs().is_empty());
        assert_eq!(store.pane_alias(&pane), Some("build"));
        // Once the terminal is listed, everything goes out together.
        receive(
            &mut store,
            &world_with_panes("owner", Some(older), &["t7"]),
            201,
        );
        let job = store.layout_jobs().pop().unwrap();
        assert_eq!(job.sent.edits.len(), 2);
    }

    /// A version zero document is seeded with the machine's title and picture and the titles of live terminals only.
    #[test]
    fn a_new_document_is_seeded_with_the_titles_of_live_terminals() {
        let (owner, live, gone) = (
            key("owner"),
            t::pane_key("owner", "t7"),
            t::pane_key("owner", "t9"),
        );
        let mut store = Store::default();
        store.set_machine_alias(&owner, "Studio");
        store.set_pane_alias(&live, "build", 5);
        store.set_pane_alias(&gone, "old", 5);
        let empty = document(0, &[], Value::Null);
        receive(
            &mut store,
            &world_with_panes("owner", Some(empty), &["t7"]),
            9,
        );
        let seed = store.layout_jobs().pop().unwrap().sent.seed;
        assert!(seed.contains(&Edit::MachineAlias(Some("Studio".into()))));
        assert!(seed.contains(&Edit::Pane(
            "t7".into(),
            Some(PaneCard {
                alias: "build".into(),
                at: 5
            })
        )));
        assert_eq!(seed.len(), 2);
    }

    /// The title of a terminal that is gone is pruned from the document, but only from a machine that lists terminals and
    /// only after the title is older than the grace period.
    #[test]
    fn a_title_of_a_missing_terminal_is_pruned_after_its_grace_period() {
        let layout = json!({"order": ["a"], "cards": {}, "panes": {
            "t7": {"alias": "keep", "at": 100},
            "t8": {"alias": "gone", "at": 100}
        }});
        let doc = document_of(1, 2, layout);
        let mut store = Store::default();
        let (kept, gone) = (t::pane_key("owner", "t7"), t::pane_key("owner", "t8"));
        // A machine that lists no terminal says nothing about them.
        receive(
            &mut store,
            &world_with_panes("owner", Some(doc.clone()), &[]),
            99_999,
        );
        assert!(store.layout_jobs().is_empty());
        assert_eq!(store.pane_alias(&gone), Some("gone"));
        // Inside the grace period it stays.
        let step = world_with_panes("owner", Some(doc.clone()), &["t7"]);
        receive(&mut store, &step, 100 + PANE_GRACE_SECONDS);
        assert!(store.layout_jobs().is_empty());
        assert_eq!(store.pane_alias(&gone), Some("gone"));
        // After it the title is removed here and the removal is queued for the document.
        receive(&mut store, &step, 101 + PANE_GRACE_SECONDS);
        assert_eq!(store.pane_alias(&gone), None);
        assert_eq!(store.pane_alias(&kept), Some("keep"));
        let job = store.layout_jobs().pop().unwrap();
        assert_eq!(job.sent.edits, [Edit::Pane("t8".into(), None)]);
        // Queued once: receiving the same document again adds nothing.
        receive(&mut store, &step, 102 + PANE_GRACE_SECONDS);
        assert_eq!(store.layout_jobs().pop().unwrap().sent.edits.len(), 1);
    }

    /// A title cut to the limit or a picture this window does not know is shown in the form the window can show, and a
    /// later write of an unrelated field leaves the document's own form as it is.
    #[test]
    fn a_title_or_picture_this_window_cannot_show_stays_in_the_document() {
        let owner = key("owner");
        let long = "x".repeat(super::super::ALIAS_LIMIT + 30);
        let layout = json!({"order": ["a"], "cards": {}, "alias": long, "emoji": "?"});
        let doc = document_of(1, 2, layout);
        let mut store = Store::default();
        receive(
            &mut store,
            &world_with_panes("owner", Some(doc.clone()), &["t7"]),
            1,
        );
        assert_eq!(
            store.machine_alias(&owner).map(|a| a.chars().count()),
            Some(super::super::ALIAS_LIMIT)
        );
        assert_eq!(store.emoji(&owner), None);
        // Showing it is no edit.
        store.capture_layouts();
        assert!(store.layout_jobs().is_empty());
        // An unrelated edit does not rewrite the fields this window could not show.
        store.set_space_alias(&owner, "a", "title", 2);
        store.capture_layouts();
        let saved = store
            .layout_jobs()
            .pop()
            .unwrap()
            .merge_save(
                || Some(doc.clone()),
                |version, value| {
                    Ok(Document {
                        version: version + 1,
                        value,
                    })
                },
            )
            .unwrap();
        assert_eq!(saved.value["layout"]["alias"], json!(long));
        assert_eq!(saved.value["layout"]["emoji"], json!("?"));
    }
}
