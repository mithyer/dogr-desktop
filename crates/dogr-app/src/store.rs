//! What Dogr keeps for itself, apart from herdr-core: local names, colours, the order of the cards, the split layout of
//! tabs and the base branch of worktrees. One small JSON file, `workspace.json`, in the settings folder.
//!
//! herdr-core owns the terminals, spaces and tabs; none of this is sent to it. A name given here is a local alias (the
//! original stays visible next to it), so another computer or the iOS app never sees it. The file is written like
//! `settings.json`: whole under another name, then renamed. A file that cannot be read gives the defaults and is kept
//! as `workspace.json.broken` (the settings page tells the person). This module is plain data (no GPUI) and is tested
//! on its own.
//!
//! Keys: a machine is its key text ([`crate::identity`]), a space or tab is its id (the `herdr.space` / `herdr.tab`
//! label, local to its machine), a pane is its key text (its machine and its terminal address). Terminal
//! numbers may repeat after a core restart, so every entry records when it was last seen and an entry not seen for
//! [`LIFE_SECONDS`] is deleted: a stale alias must not stick to a new terminal.
// TEST:store::tests (this file)
use crate::dgrn_hosts::DgrnHost;
use crate::groups::{ALL_ID, Group, GroupListing, normalized_emoji};
use crate::model::Remembered;
use crate::rex_hosts::{RexHost, Seen};
use crate::world_view::{MachineView, PaneView, TabView, WorkspaceView};
use dogr_shell::{Machine, Workspace};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The file name inside the settings folder.
pub const FILE: &str = "workspace.json";

/// The format version this build writes while the person has no Rex server and no dogr-backend core; a file with a
/// version above [`DGRN_VERSION`] was written by a newer build and is kept aside.
/// Format 2 names machines and panes by the library's ids ([`crate::identity`]); format 1 ([`legacy::FROM`]) named them by
/// text and is upgraded when it is read ([`legacy::upgrade`]).
pub const VERSION: u32 = 2;

/// The format version this build writes while the file holds Rex servers ([`Data::rex_hosts`]). Format 3 is format 2 with
/// that one list added. It is written ONLY then: a person who never adds a Rex server keeps a format 2 file that an
/// older build still reads, and one who removes the last Rex server gets a format 2 file again.
pub const REX_VERSION: u32 = 3;

/// The format version this build writes while the file holds dogr-backend cores ([`Data::dgrn_hosts`]). Format 4 is format
/// 3 with that one list added (it keeps the Rex servers too). It is written ONLY then, for the same reason as format 3:
/// a build from before dogr-backend cores would read a format 3 file, not know the list, and drop it at its next flush, so
/// it must meet a format it refuses (and sets aside) instead. A person who has no such core keeps format 2 or 3.
pub const DGRN_VERSION: u32 = 4;

/// The format version this build writes once the list of cores has been made ([`Data::cores_listed`]): from then on the
/// herdr-core sessions are records of the same list as the dogr-backend cores ([`Data::dgrn_hosts`], one record per
/// core, either kind). Format 5 is format 4 with that flag added. An older build would read a herdr-core record as a
/// dogr-backend core and start the wrong program, so it must meet a format it refuses (and sets aside) instead.
pub const CORES_VERSION: u32 = 5;

/// The file name that the file of format 2 is kept under, once, when it is first replaced by one of format 3 or 4 (the way
/// back to a build from before Rex servers; see "Rollback" in `docs/design.md`).
pub const V2_COPY: &str = "workspace.v2.json";

/// The file name that the file of format 3 is kept under, once, when it is first replaced by one of format 4 (the way back
/// to a build from before dogr-backend cores; see "Rollback" in `docs/design.md`).
pub const V3_COPY: &str = "workspace.v3.json";

/// The file name that the file of format 4 is kept under, once, when it is first replaced by one of format 5 (the way back
/// to a build from before herdr-core sessions became records; see "Rollback" in `docs/design.md`).
pub const V4_COPY: &str = "workspace.v4.json";

/// The file name that the file of format 1 is kept under, once, when it is upgraded (the way back; see "Rollback" in
/// `docs/dogr-shell-integration.md`).
pub const V1_COPY: &str = "workspace.v1.json";

/// Just the format number of a saved file, read before the rest so that the right reader is chosen.
#[derive(Deserialize)]
struct Probe {
    /// The format version, first in the file.
    version: u32,
}

/// The time now in unix seconds (0 when the clock is before 1970), the `now` that the store's functions take.
pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// How long an entry that is not seen again is kept: seven days.
pub const LIFE_SECONDS: u64 = 7 * 24 * 3600;

/// `seen` is refreshed only when it is this old (one hour), so a refresh of the world does not write the file.
const TOUCH_SECONDS: u64 = 3600;

/// How many colours a space can have (herdr-app's list uses six: the theme's ansi 6, 3, 4, 5, 2, 1).
pub const COLOUR_SLOTS: usize = 6;

/// The longest alias that is kept, in characters.
pub const ALIAS_LIMIT: usize = 120;

/// How many closed workspaces' folders are kept for a machine. The "new workspace" page shows only a few of them
/// (`menu::RECENT_SHOWN`); the rest is room, because folders that are open again are dropped from the list and the page
/// hides the ones that are open now.
pub const CLOSED_KEEP: usize = 20;

/// The name the core and herdr-app give the home space; it takes no colour of its own.
const HOME_SPACE: &str = "~";

/// How the space list is arranged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Cards in the person's order, with tab groups and worktrees inside.
    #[default]
    Tree,
    /// The cards that need a person first, in the order they began to wait.
    Urgency,
}

/// Which way a split divides its area.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SplitDir {
    /// The two parts are side by side (a new pane at the right).
    Right,
    /// The two parts are one above the other (a new pane below).
    Down,
}

/// The split layout of one tab: panes at the leaves.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum SplitNode {
    /// One pane, by terminal address.
    Leaf {
        /// The terminal address (`t7`, `box/t7`).
        pane: String,
    },
    /// Two parts.
    Split {
        /// Which way the area is divided.
        dir: SplitDir,
        /// The share of the first part, between 0 and 1.
        ratio: f32,
        /// The left or upper part.
        first: Box<SplitNode>,
        /// The right or lower part.
        second: Box<SplitNode>,
    },
}

/// The split layout of a tab and when it was last seen.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TabSplits {
    /// The tree.
    pub tree: SplitNode,
    /// Unix seconds when the tab was last seen.
    #[serde(default)]
    pub seen: u64,
}

/// Synchronization of the subset of workspace fields that belongs to the owning core.
pub(crate) mod layout;

/// Reading the saved file of format 1 (machines and panes named by text) and giving its keys the ids of the library.
pub mod legacy;

/// What Dogr last saw of a space whose folder is a linked git worktree: enough to draw the card where it hung and to
/// make the worktree again if its folder is deleted outside Dogr (see `workspaces::build` and `ui/missing_area.rs`).
/// Written whenever git's answer for the space's folder is known, so it is the last time the folder was seen alive.
// TEST:store::tests[a_worktree_memory_is_kept_and_written_only_when_it_changes]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeMemory {
    /// The worktree's folder (the top of its work tree), the one that goes missing.
    pub top: String,
    /// The git directory of the worktree (inside the common directory).
    pub git_dir: String,
    /// The common git directory of the repository: names the main checkout and the card the worktree hangs in.
    pub common_dir: String,
    /// The branch, or the short commit when the head was detached.
    pub branch: String,
    /// The head was not on a branch, so there is no branch to restore from.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub detached: bool,
}

/// What is kept about one space.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SpaceData {
    /// The person's own name for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    /// The name the space had when Dogr first saw it with a real one (the name of its folder, as the core gave it then).
    /// The card keeps this name when the space is not named by a layout document: without it the name follows the
    /// first pane's folder, and changes when that pane is closed or its program moves to another folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// Its colour slot, `0..COLOUR_SLOTS`; none for the home space and for a space that is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colour: Option<u8>,
    /// The branch a worktree made by Dogr was made from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// The space (card) a worktree was made or opened from: the worktree hangs inside that card when several cards
    /// hold the same repository (see `workspaces::build`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// The folder of a card that has no terminal: set when the card's last terminal was closed (a "hollow" card, see
    /// `hollow.rs`; before 2026-12-09 only a main checkout that still had worktrees was kept). The core knows a space only
    /// through its live terminals, so Dogr remembers the card here and puts it back into every world that arrives. None
    /// for a space that has terminals.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hollow: Option<String>,
    /// What was last seen of the space's folder while it was a linked worktree; none for a space that is not one. It is
    /// replaced at every answer of git for the folder, so it never outlives a change of the folder or of its kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<WorktreeMemory>,
    /// The folder the person gave the workspace in Dogr, instead of the one the core's layout document says (the
    /// document is shared with herdr-app, so Dogr never writes it). Applied to every world that arrives, see
    /// `DogrApp::with_folders`; none while the core's own folder is used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// The pane that was chosen last among the panes of this card (a worktree's panes count for the card they hang in).
    /// A click on the card chooses it again instead of the most urgent pane, and a folded card names it. A pane that is
    /// gone is simply not found any more (see `Card::remembered`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_pane: Option<String>,
    /// The person gave the space a commander (the switch of a new space, or "Start the Commander" in the card's menu). It
    /// stays until they remove it, so a card whose commander was closed can say so and bring it back; its conversation is
    /// kept by `dgrm`, not here.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub commander: bool,
    /// The agents that the commander of the space directs send notifications of their own, too. Off at first: the commander
    /// speaks for them (see `commander::Commanders::speaks_for`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub agents_notify: bool,
    /// The order of the tab groups and the worktrees inside its card (keys `tab:<id>` and `worktree:<id>`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tab_order: Vec<String>,
    /// Unix seconds when the space was last seen.
    #[serde(default)]
    pub seen: u64,
}

/// What is kept about one machine.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MachineData {
    /// The person's own name for the machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    /// The picture the machine wears (one of `groups::EMOJI`); none means the automatic round badge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji: Option<String>,
    /// How its space list is arranged.
    #[serde(default)]
    pub mode: Mode,
    /// Whether the cards are folded to one line each.
    #[serde(default)]
    pub fold: bool,
    /// The order of the space cards (space ids).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub space_order: Vec<String>,
    /// Its spaces by id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub spaces: BTreeMap<String, SpaceData>,
    /// The folders of the workspaces that were closed, the latest first, at most [`CLOSED_KEEP`]. Not cleaned by age (a
    /// folder is useful for longer than a pane's alias is), only by count and by being open again. The "new workspace"
    /// page offers them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub closed: Vec<String>,
    /// The split layout of its tabs by tab id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub splits: BTreeMap<String, TabSplits>,
}

/// What is kept about one pane.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PaneData {
    /// The person's own name for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    /// Unix seconds when the pane was last seen.
    #[serde(default)]
    pub seen: u64,
    /// Unix seconds when the alias was given (shared as `at` in the core's document: a name set a moment ago is not
    /// pruned as the name of a terminal that is gone just because this window's world has not caught up yet). 0 when
    /// unknown (an alias made before the field existed).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub named: u64,
}

/// Whether a number is zero (serde's skip rule for [`PaneData::named`]).
///
/// # Parameters
/// - `value`: the number.
fn is_zero(value: &u64) -> bool {
    *value == 0
}

/// The whole file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Data {
    /// The format version, first in the file.
    pub version: u32,
    /// The machines by key text ([`crate::identity`]).
    #[serde(default)]
    pub machines: BTreeMap<String, MachineData>,
    /// The panes by terminal address.
    #[serde(default)]
    pub panes: BTreeMap<String, PaneData>,
    /// The groups of machines the person made, in their order (the built-in group of all machines is not in this list).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<Group>,
    /// The listing of the built-in group of all machines (list kind, fold switch, order of cards), kept apart from the groups.
    #[serde(default, skip_serializing_if = "is_default_listing")]
    pub all_listing: GroupListing,
    /// What was chosen when the window was last used (group, machine, space, pane); the next start opens on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<Remembered>,
    /// Unsent workspace edits indexed by permanent core/session ID, not by the editable machine name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    layout_outbox: BTreeMap<String, layout::Outbox>,
    /// The Rex servers the person added, in the order they were added. Present only in format 3 (see [`REX_VERSION`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rex_hosts: Vec<RexHost>,
    /// The dogr-backend cores the person added, in the order they were added. Present only in format 4 (see
    /// [`DGRN_VERSION`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dgrn_hosts: Vec<DgrnHost>,
    /// Whether the list of cores above holds every core of the person, the herdr-core sessions included. A file from
    /// before format 5 has no such key (`false`): the core it used was not a record then, so the first start that knows
    /// records makes one for it ([`Store::list_cores`]). A brand new file starts with `true`. Present only in format 5.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cores_listed: bool,
    /// How many times the person started each coding agent from a card's "add to workspace" menu, by the agent's table
    /// key (`claude`, `codex`). One count for all machines: it is a habit of the person, not of a computer, so a
    /// machine seen for the first time already lists the agents in the person's order. The menu sorts by it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub agent_uses: BTreeMap<String, u64>,
}

/// Serde helper: a listing nobody changed is left out of the file.
fn is_default_listing(listing: &GroupListing) -> bool {
    *listing == GroupListing::default()
}

impl Default for Data {
    fn default() -> Data {
        Data {
            version: VERSION,
            machines: BTreeMap::new(),
            panes: BTreeMap::new(),
            groups: Vec::new(),
            all_listing: GroupListing::default(),
            last: None,
            layout_outbox: BTreeMap::new(),
            rex_hosts: Vec::new(),
            dgrn_hosts: Vec::new(),
            cores_listed: false,
            agent_uses: BTreeMap::new(),
        }
    }
}

/// The data of a folder and what went wrong while reading it.
#[derive(Debug)]
pub struct Loaded {
    /// The store (empty when there is no usable file).
    pub store: Store,
    /// Set when a file existed but could not be used: the reason. The file was kept as `workspace.json.broken`.
    pub problem: Option<String>,
}

/// The data and the folder it is written to.
#[derive(Debug, Default)]
pub struct Store {
    /// What is kept.
    data: Data,
    /// The settings folder; `None` when the system gives no place for it (then nothing is written).
    dir: Option<PathBuf>,
    /// Whether `data` has changes that are not written yet.
    dirty: bool,
    /// Shared projections currently tracked under this window's machine keys.
    layout_tracking: BTreeMap<String, layout::Tracking>,
    /// The text of an old-format file whose copy ([`V1_COPY`]) could not be written when the file was read. While it is
    /// set, [`Store::flush`] first tries to write the copy again and does not replace the file before that worked, so
    /// the original is never lost to an upgrade.
    original_to_keep: Option<String>,
}

/// Keeps the text of an old-format file once as [`V1_COPY`] in the settings folder.
///
/// The copy is made from the text that was READ (not by copying the live file again, which another window could have
/// rewritten meanwhile) and is created exclusively, so an existing copy is never replaced: the first one is the state
/// before any upgrade.
///
/// # Parameters
/// - `dir`: the settings folder.
/// - `text`: the old file as it was read.
///
/// # Returns
/// `Ok(())` when the copy exists afterwards (written now or kept from before); an error when it could not be written
/// (a half-written copy is removed, so a later try is not mistaken for a finished one).
// TEST:store::tests[an_existing_copy_is_never_overwritten, a_failed_copy_holds_back_the_new_file_until_it_works, the_old_copy_is_kept_once]
fn keep_original(dir: &Path, text: &str) -> std::io::Result<()> {
    keep_copy(dir, V1_COPY, text)
}

/// Keeps the text of a file under another name, once, the way [`keep_original`] does (a copy that exists stays, a
/// half-written one is removed).
///
/// # Parameters
/// - `dir`: the settings folder.
/// - `name`: the file name of the copy ([`V1_COPY`], [`V2_COPY`] or [`V3_COPY`]).
/// - `text`: the file as it was read.
///
/// # Returns
/// `Ok(())` when the copy exists afterwards; an error when it could not be written.
// TEST:store::tests[an_existing_copy_is_never_overwritten, the_first_rex_host_makes_format_3_and_keeps_the_format_2_file_once]
fn keep_copy(dir: &Path, name: &str, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let copy = dir.join(name);
    let mut file = match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&copy)
    {
        Ok(file) => file,
        // A copy exists: it is the first one and stays.
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Ok(()),
        Err(e) => return Err(e),
    };
    let written = file
        .write_all(text.as_bytes())
        .and_then(|()| file.sync_all());
    if written.is_err() {
        drop(file);
        let _ = std::fs::remove_file(&copy);
    }
    written
}

/// Keeps an alias: trimmed, cut to [`ALIAS_LIMIT`] characters, and none when nothing is left.
///
/// # Parameters
/// - `text`: what the person typed.
// TEST:store::tests[an_alias_is_trimmed_cut_and_cleared]
fn clean_alias(text: &str) -> Option<String> {
    let text: String = text.trim().chars().take(ALIAS_LIMIT).collect();
    let text = text.trim_end().to_owned();
    (!text.is_empty()).then_some(text)
}

/// The keys once each, in the order given.
///
/// # Parameters
/// - `machines`: machine keys that may repeat.
fn unique(machines: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(machines.len());
    for machine in machines {
        if !out.contains(machine) {
            out.push(machine.clone());
        }
    }
    out
}

/// Puts the ids that are still present in the saved order, then the ones that are new in the order the core lists them.
///
/// # Parameters
/// - `present`: the ids now, in the core's order.
/// - `saved`: the order the person made (may hold ids that are gone).
///
/// # Returns
/// Every present id once. A new space shows up at the end until it is moved.
// TEST:store::tests[a_saved_order_keeps_what_is_present_and_adds_what_is_new]
pub fn ordered(present: &[String], saved: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(present.len());
    for id in saved {
        if present.contains(id) && !out.contains(id) {
            out.push(id.clone());
        }
    }
    for id in present {
        if !out.contains(id) {
            out.push(id.clone());
        }
    }
    out
}

/// The key a tab's split layout is kept under: the space's id and the tab's id. The tab id alone is not enough, because
/// the core only promises that tab ids are unique inside a space.
///
/// # Parameters
/// - `space`: the space id.
/// - `tab`: the tab id.
// TEST:store::tests[a_splits_key_names_the_space_and_the_tab]
pub fn splits_key(space: &str, tab: &str) -> String {
    format!("{space}/{tab}")
}

impl Store {
    /// An empty store that writes to a folder.
    ///
    /// # Parameters
    /// - `dir`: the settings folder, or `None` to keep everything in memory.
    pub fn empty(dir: Option<PathBuf>) -> Store {
        Store {
            dir,
            ..Self::default()
        }
    }

    /// Reads the file of a folder and drops entries that were not seen for [`LIFE_SECONDS`].
    ///
    /// # Parameters
    /// - `dir`: the settings folder; a missing file gives an empty store without a problem; `None` keeps everything in
    ///   memory.
    /// - `now`: unix seconds now.
    ///
    /// # Returns
    /// The store, and a problem text when the file could not be read or parsed or was written by a newer build (it is
    /// then copied to `workspace.json.broken` and the store starts empty).
    // TEST:store::tests[a_missing_file_gives_an_empty_store, a_broken_file_is_kept_and_an_empty_store_is_used, a_newer_file_is_kept_aside, old_entries_are_deleted_when_the_file_is_read, a_file_of_format_1_is_upgraded_and_the_old_one_is_kept, the_old_copy_is_kept_once]
    pub fn load(dir: Option<&Path>, now: u64) -> Loaded {
        let Some(dir) = dir else {
            return Loaded {
                store: Store::empty(None),
                problem: None,
            };
        };
        let path = dir.join(FILE);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // Nothing was saved before: there is no old core to turn into a record, so the list is whole from the
                // start (a person who has no machine yet is asked to add one instead).
                let mut store = Store::empty(Some(dir.to_owned()));
                store.data.cores_listed = true;
                return Loaded {
                    store,
                    problem: None,
                };
            }
            Err(e) => return Self::broken(dir, format!("cannot read the file ({e})")),
        };
        // The format number first: a file of the old format is read as the old shape and upgraded, a newer one is left
        // alone, the rest is read as it is.
        let version = match serde_json::from_str::<Probe>(&text) {
            Ok(probe) => probe.version,
            Err(e) => return Self::broken(dir, e.to_string()),
        };
        if version > CORES_VERSION {
            return Self::broken(
                dir,
                format!("written by a newer version (format {version})"),
            );
        }
        let (data, upgraded) = if version == legacy::FROM {
            match serde_json::from_str::<legacy::V1>(&text) {
                Ok(old) => (legacy::upgrade(old), true),
                Err(e) => return Self::broken(dir, e.to_string()),
            }
        } else {
            match serde_json::from_str::<Data>(&text) {
                Ok(data) => (data, false),
                Err(e) => return Self::broken(dir, e.to_string()),
            }
        };
        // The file of format 1 is kept once beside the new one, so that a build from before the migration can still
        // read it. A failed copy does not stop the upgrade (the data is in memory either way), but the text is held
        // and the first flush that would replace the file tries again first: the original must not be lost.
        let original_to_keep = if upgraded {
            keep_original(dir, &text).err().map(|_| text)
        } else {
            None
        };
        let mut store = Store {
            data,
            dir: Some(dir.to_owned()),
            // The upgraded content has to be written in the new format at the next flush.
            dirty: upgraded,
            original_to_keep,
            ..Self::default()
        };
        store.gc(now);
        Loaded {
            store,
            problem: None,
        }
    }

    /// An empty store, after keeping an unusable file as `workspace.json.broken`.
    ///
    /// # Parameters
    /// - `dir`: the settings folder.
    /// - `reason`: why the file cannot be used.
    fn broken(dir: &Path, reason: String) -> Loaded {
        // A failed copy is not worth stopping for: the empty store is used either way.
        let _ = std::fs::copy(dir.join(FILE), dir.join(format!("{FILE}.broken")));
        Loaded {
            store: Store::empty(Some(dir.to_owned())),
            problem: Some(reason),
        }
    }

    /// What is kept, for reading.
    pub fn data(&self) -> &Data {
        &self.data
    }

    /// Whether something changed since the last [`Store::flush`].
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Writes the file when something changed (the folder is made if it is missing).
    ///
    /// # Returns
    /// `Ok(())` when nothing had to be written or the write worked; an error when the folder or file cannot be
    /// written, or when the copy of an old-format file is still missing (the file is then left as it is). The file is
    /// written whole under another name and then renamed, so a crash cannot leave half a file.
    // TEST:store::tests[save_then_load_gives_the_same_data, nothing_is_written_when_nothing_changed, a_failed_copy_holds_back_the_new_file_until_it_works]
    pub fn flush(&mut self) -> std::io::Result<()> {
        self.capture_layouts();
        if !self.dirty {
            return Ok(());
        }
        let Some(dir) = &self.dir else {
            self.dirty = false;
            return Ok(());
        };
        std::fs::create_dir_all(dir)?;
        // The old file is the only record of the state before the upgrade: replace it only when its copy exists.
        if let Some(original) = &self.original_to_keep {
            keep_original(dir, original)?;
            self.original_to_keep = None;
        }
        // The format follows what the file holds: 4 only while there are dogr-backend cores, 3 only while there are Rex
        // servers, so that nobody who does not use them is moved to a format an older build cannot read.
        self.data.version = if self.data.cores_listed {
            CORES_VERSION
        } else if !self.data.dgrn_hosts.is_empty() {
            DGRN_VERSION
        } else if !self.data.rex_hosts.is_empty() {
            REX_VERSION
        } else {
            VERSION
        };
        // A file that is about to be replaced by a newer format is kept once first, for the same reason as the copy of
        // format 1: it is the only record of the state before. Format 2 is kept when the file leaves it (for 3 or 4),
        // format 3 when it becomes 4. The flush does not go on without the copy.
        if self.data.version > VERSION
            && let Ok(on_disk) = std::fs::read_to_string(dir.join(FILE))
            && let Ok(probe) = serde_json::from_str::<Probe>(&on_disk)
            && probe.version < self.data.version
        {
            // The copy is named after the format of the file that is about to go (formats 2, 3 and 4 have one).
            let name = match probe.version {
                VERSION => Some(V2_COPY),
                REX_VERSION => Some(V3_COPY),
                DGRN_VERSION => Some(V4_COPY),
                _ => None,
            };
            if let Some(name) = name {
                keep_copy(dir, name, &on_disk)?;
            }
        }
        let mut text = serde_json::to_string_pretty(&self.data).map_err(std::io::Error::other)?;
        text.push('\n');
        let target = dir.join(FILE);
        let temporary = dir.join(format!("{FILE}.{}.tmp", std::process::id()));
        std::fs::write(&temporary, text)?;
        std::fs::rename(&temporary, &target).inspect_err(|_| {
            let _ = std::fs::remove_file(&temporary);
        })?;
        self.dirty = false;
        Ok(())
    }

    /// The data of a machine, made if it is missing.
    fn machine_mut(&mut self, machine: &str) -> &mut MachineData {
        self.data.machines.entry(machine.to_owned()).or_default()
    }

    /// The data of a space, made if it is missing.
    fn space_mut(&mut self, machine: &str, space: &str) -> &mut SpaceData {
        self.machine_mut(machine)
            .spaces
            .entry(space.to_owned())
            .or_default()
    }

    // ----- Rex servers ---------------------------------------------------------------------------------------------

    /// The Rex servers the person added, in the order they were added.
    pub fn rex_hosts(&self) -> &[RexHost] {
        &self.data.rex_hosts
    }

    /// Adds a Rex server to the list; the file becomes format 3 at the next flush.
    ///
    /// # Parameters
    /// - `host`: the record; its id must be new (see `rex_hosts::new_id`).
    ///
    /// # Returns
    /// `false` and nothing changed when a record with that id is kept already.
    // TEST:store::tests[the_first_rex_host_makes_format_3_and_keeps_the_format_2_file_once]
    pub fn add_rex_host(&mut self, host: RexHost) -> bool {
        if self.data.rex_hosts.iter().any(|kept| kept.id == host.id) {
            return false;
        }
        self.data.rex_hosts.push(host);
        self.dirty = true;
        true
    }

    /// Removes a Rex server from the list. What the person saved under its machine's key (names, colours, the order of
    /// its cards) is left to the ordinary ageing of entries, so that adding the same server again within a week finds it
    /// as it was.
    ///
    /// # Parameters
    /// - `id`: the record's id.
    ///
    /// # Returns
    /// `true` when a record was removed. Removing the last one makes the file format 2 again at the next flush.
    // TEST:store::tests[the_last_rex_host_going_away_returns_the_file_to_format_2]
    pub fn remove_rex_host(&mut self, id: &str) -> bool {
        let before = self.data.rex_hosts.len();
        self.data.rex_hosts.retain(|host| host.id != id);
        let removed = self.data.rex_hosts.len() != before;
        self.dirty |= removed;
        removed
    }

    // ----- dogr-backend cores --------------------------------------------------------------------------------------

    /// The dogr-backend cores the person added, in the order they were added.
    pub fn dgrn_hosts(&self) -> &[DgrnHost] {
        &self.data.dgrn_hosts
    }

    /// Adds a dogr-backend core to the list; the file becomes format 4 at the next flush.
    ///
    /// # Parameters
    /// - `host`: the record; its id must be new (see `dgrn_hosts::new_id`).
    ///
    /// # Returns
    /// `false` and nothing changed when a record with that id is kept already.
    // TEST:store::tests[the_first_dgrn_host_makes_format_4_and_keeps_the_older_file_once]
    pub fn add_dgrn_host(&mut self, host: DgrnHost) -> bool {
        if self.data.dgrn_hosts.iter().any(|kept| kept.id == host.id) {
            return false;
        }
        self.data.dgrn_hosts.push(host);
        self.dirty = true;
        true
    }

    /// Reveals a hidden core record so its own host card appears in the machines column.
    ///
    /// # Parameters
    /// - `id`: the record's id.
    /// - `name`: the name typed by the user; when non-empty it replaces the record's default name.
    ///
    /// # Returns
    /// `true` when the record exists.
    // TEST:store::tests[a_hidden_dgrn_host_can_be_shown_again_and_keeps_backward_compat]
    pub fn show_dgrn_host(&mut self, id: &str, name: &str) -> bool {
        let Some(host) = self.data.dgrn_hosts.iter_mut().find(|host| host.id == id) else {
            return false;
        };
        if host.hide_host {
            host.hide_host = false;
            self.dirty = true;
        }
        if let Some(clean) = crate::dgrn_hosts::clean_name(name)
            && host.name != clean
        {
            host.name = clean;
            self.dirty = true;
        }
        true
    }

    /// Removes a dogr-backend core from the list. What the person saved under its machines' keys (names, colours, the order
    /// of their cards) is left to the ordinary ageing of entries, so that adding the same core again within a week finds
    /// it as it was. The core's own session and terminals are not touched.
    ///
    /// # Parameters
    /// - `id`: the record's id.
    ///
    /// # Returns
    /// `true` when a record was removed. Removing the last one makes the file format 3 or 2 again at the next flush.
    // TEST:store::tests[the_last_dgrn_host_going_away_returns_the_file_to_the_format_it_needs]
    pub fn remove_dgrn_host(&mut self, id: &str) -> bool {
        let before = self.data.dgrn_hosts.len();
        self.data.dgrn_hosts.retain(|host| host.id != id);
        let removed = self.data.dgrn_hosts.len() != before;
        self.dirty |= removed;
        removed
    }

    /// Keeps the id of the computer a dogr-backend core runs on, as the core's first world told it. The id of a local
    /// core is adopted when it changes (a core made again gets a new one): there is no other computer to mistake it for,
    /// unlike a Rex server (see [`Store::note_rex_host_id`]).
    ///
    /// # Parameters
    /// - `id`: the record's id.
    /// - `host_id`: the core's own id for its first machine.
    ///
    /// # Returns
    /// `true` when the record now holds a different id than before (the card of the core changes its key at the next
    /// world); `false` when there is no such record or nothing changed.
    // TEST:store::tests[a_dogr_backend_core_keeps_the_id_of_its_computer_and_adopts_a_new_one]
    pub fn note_dgrn_host_id(&mut self, id: &str, host_id: &str) -> bool {
        let Some(host) = self.data.dgrn_hosts.iter_mut().find(|host| host.id == id) else {
            return false;
        };
        if host.host_id.as_deref() == Some(host_id) {
            return false;
        }
        host.host_id = Some(host_id.to_owned());
        self.dirty = true;
        true
    }

    /// Whether the list of cores holds every core of the person (see [`Data::cores_listed`]).
    pub fn cores_listed(&self) -> bool {
        self.data.cores_listed
    }

    /// Makes the list of cores whole, once: a file from before herdr-core sessions were records gets one record for the
    /// session the window used then, under the id the old single connection had (so that every name, colour, order and
    /// layout the person saved for its machines is found again). After this the file is format 5.
    ///
    /// # Parameters
    /// - `session`: the session the old window talked to, when it was the person's own core (`None` when it was a
    ///   temporary core, or the run is tied to a core by the environment: nothing is added then and the list is not
    ///   marked whole, so a later ordinary run still migrates).
    ///
    /// # Returns
    /// `true` when the store changed.
    // TEST:store::tests[an_old_file_gets_one_record_for_its_session_once, a_new_file_starts_with_a_whole_list_of_cores]
    pub fn list_cores(&mut self, session: Option<&str>) -> bool {
        if self.data.cores_listed {
            return false;
        }
        let Some(session) = session else {
            return false;
        };
        let record = crate::dgrn_hosts::legacy_host(session);
        if !self.data.dgrn_hosts.iter().any(|kept| kept.id == record.id) {
            self.data.dgrn_hosts.insert(0, record);
        }
        self.data.cores_listed = true;
        self.dirty = true;
        true
    }

    /// Notes the identity a server gave at a connection: kept the first time, compared after that.
    ///
    /// # Parameters
    /// - `id`: the record's id.
    /// - `host_id`: the server's own `host_id` from the handshake.
    ///
    /// # Returns
    /// `None` when there is no such record; otherwise [`Seen::First`] (kept now), [`Seen::Same`] or [`Seen::Other`]
    /// (another server answers at this address: nothing is changed, and the caller says so).
    // TEST:store::tests[a_server_identity_is_kept_once_and_a_different_one_is_reported]
    pub fn note_rex_host_id(&mut self, id: &str, host_id: &str) -> Option<Seen> {
        let host = self.data.rex_hosts.iter_mut().find(|host| host.id == id)?;
        match host.host_id.as_deref() {
            None => {
                host.host_id = Some(host_id.to_owned());
                self.dirty = true;
                Some(Seen::First)
            }
            Some(kept) if kept == host_id => Some(Seen::Same),
            Some(_) => Some(Seen::Other),
        }
    }

    // ----- aliases -------------------------------------------------------------------------------------------------

    /// The person's name for a machine.
    ///
    /// # Parameters
    /// - `machine`: its key.
    pub fn machine_alias(&self, machine: &str) -> Option<&str> {
        self.data.machines.get(machine)?.alias.as_deref()
    }

    /// Gives a machine a name; empty text takes it away. Shared with the other windows of the same core (and the phone)
    /// through the layout document, see `store::layout`, when the machine's core keeps one.
    ///
    /// # Parameters
    /// - `machine`: its key.
    /// - `alias`: what the person typed.
    // TEST:store::tests[an_alias_is_trimmed_cut_and_cleared, aliases_are_kept_per_entry]
    pub fn set_machine_alias(&mut self, machine: &str, alias: &str) {
        let alias = clean_alias(alias);
        if self.machine_alias(machine).map(str::to_owned) != alias {
            self.machine_mut(machine).alias = alias;
            self.dirty = true;
        }
    }

    /// The person's name for a space.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the space id.
    pub fn space_alias(&self, machine: &str, space: &str) -> Option<&str> {
        self.data
            .machines
            .get(machine)?
            .spaces
            .get(space)?
            .alias
            .as_deref()
    }

    /// Gives a space a local name; empty text takes it away.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the space id.
    /// - `alias`: what the person typed.
    /// - `now`: unix seconds now (the entry counts as seen).
    pub fn set_space_alias(&mut self, machine: &str, space: &str, alias: &str, now: u64) {
        let alias = clean_alias(alias);
        if self.space_alias(machine, space).map(str::to_owned) != alias {
            let entry = self.space_mut(machine, space);
            entry.alias = alias;
            entry.seen = now;
            self.dirty = true;
        }
    }

    /// The name a space had when it was first seen (see [`SpaceData::origin`]).
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the space id.
    pub fn space_origin(&self, machine: &str, space: &str) -> Option<&str> {
        self.data
            .machines
            .get(machine)?
            .spaces
            .get(space)?
            .origin
            .as_deref()
    }

    /// The original name of a space card, the one a rename can be undone to: the name a layout document gave it (that
    /// is a person's choice, so it is followed), else the name it had when it was first seen, else the core's name now.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the space as the world lists it.
    // TEST:store::tests[a_space_keeps_the_name_it_was_first_seen_with]
    pub fn original_name(&self, machine: &str, space: &Workspace) -> String {
        if space.named() {
            return space.label.clone();
        }
        self.space_origin(machine, space.space_id())
            .map_or_else(|| space.label.clone(), str::to_owned)
    }

    /// The title of a space card: the person's own name for it, else its original name.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the space as the world lists it.
    // TEST:store::tests[a_space_keeps_the_name_it_was_first_seen_with]
    pub fn space_title(&self, machine: &str, space: &Workspace) -> String {
        self.space_alias(machine, space.space_id())
            .map_or_else(|| self.original_name(machine, space), str::to_owned)
    }

    /// The person's name for a pane.
    ///
    /// # Parameters
    /// - `address`: the pane's key.
    pub fn pane_alias(&self, address: &str) -> Option<&str> {
        self.data.panes.get(address)?.alias.as_deref()
    }

    /// Gives a pane a name; empty text takes it away (and the entry with it). Shared like a machine's name (see
    /// [`Store::set_machine_alias`]), under the core's own address of the terminal.
    ///
    /// # Parameters
    /// - `address`: the pane's key.
    /// - `alias`: what the person typed.
    /// - `now`: unix seconds now (the entry counts as seen).
    pub fn set_pane_alias(&mut self, address: &str, alias: &str, now: u64) {
        match clean_alias(alias) {
            Some(alias) => {
                if self.pane_alias(address) != Some(alias.as_str()) {
                    self.data.panes.insert(
                        address.to_owned(),
                        PaneData {
                            alias: Some(alias),
                            seen: now,
                            named: now,
                        },
                    );
                    self.dirty = true;
                }
            }
            None => {
                if self.data.panes.remove(address).is_some() {
                    self.dirty = true;
                }
            }
        }
    }

    // ----- colours and the other things a refresh of the world keeps up -------------------------------------------

    /// Keeps the entries of what the world shows up to date: every space of the machine has an entry that counts as
    /// seen, a space that names itself keeps the name it has the first time (`SpaceData::origin`), new spaces get a colour, spaces that are gone give theirs back, and panes and tabs that have entries count
    /// as seen. An empty list of spaces changes nothing: a failed read lists no spaces, and forgetting every colour then
    /// would hand them out again in a different order on the next good read.
    ///
    /// herdr-app's rule for colours: a new space takes the least used colour, the first one on a tie; the home space
    /// `~` takes none.
    ///
    /// # Parameters
    /// - `machine`: the machine as the world lists it.
    /// - `now`: unix seconds now.
    ///
    /// # Returns
    /// `true` when something changed (the caller flushes).
    // TEST:store::tests[the_first_six_spaces_take_the_six_colours_in_order, a_colour_stays_when_the_list_changes_around_it, a_vanished_space_frees_its_colour, an_empty_list_changes_nothing, the_home_space_takes_no_colour, a_refresh_writes_seen_only_when_it_is_old]
    pub fn sync(&mut self, machine: &Machine, now: u64) -> bool {
        if machine.workspaces.is_empty() {
            return false;
        }
        let name = machine.key();
        let name = name.as_str();
        let before_dirty = self.dirty;
        let mut changed = false;

        // Spaces: an entry for each, and `seen`.
        for space in &machine.workspaces {
            let known = self
                .data
                .machines
                .get(name)
                .is_some_and(|m| m.spaces.contains_key(space.space_id()));
            let entry = self.space_mut(name, space.space_id());
            if !known {
                changed = true;
            }
            if now.saturating_sub(entry.seen) >= TOUCH_SECONDS {
                entry.seen = now;
                changed = true;
            }
            // The name it has now is the name it keeps (see `SpaceData::origin`). A space whose name is still its id
            // has no real name yet (no folder known), and the implicit space and a named space need no memory.
            if entry.origin.is_none()
                && !space.named()
                && !space.implicit
                && !space.label.is_empty()
                && space.label != space.space_id()
            {
                entry.origin = Some(space.label.clone());
                changed = true;
            }
        }
        // Colours: spaces that are gone give theirs back.
        let present: Vec<&str> = machine.workspaces.iter().map(|s| s.space_id()).collect();
        let data = self.machine_mut(name);
        for (id, entry) in data.spaces.iter_mut() {
            if entry.colour.is_some() && !present.contains(&id.as_str()) {
                entry.colour = None;
                changed = true;
            }
        }
        // New spaces take the least used colour, the first one on a tie.
        for space in &machine.workspaces {
            let has = data
                .spaces
                .get(space.space_id())
                .is_some_and(|e| e.colour.is_some());
            if has || space.label == HOME_SPACE {
                continue;
            }
            let mut uses = [0usize; COLOUR_SLOTS];
            for entry in data.spaces.values() {
                if let Some(slot) = entry.colour.map(usize::from).filter(|s| *s < COLOUR_SLOTS) {
                    uses[slot] += 1;
                }
            }
            // `min_by_key` keeps the first of equal keys, which is the tie rule.
            let slot = (0..COLOUR_SLOTS).min_by_key(|s| uses[*s]).unwrap_or(0);
            if let Some(entry) = data.spaces.get_mut(space.space_id()) {
                entry.colour = u8::try_from(slot).ok();
                changed = true;
            }
        }
        // Tabs with a split layout and panes with an alias count as seen.
        for (space, tab) in machine
            .workspaces
            .iter()
            .flat_map(|s| s.tabs.iter().map(move |t| (s, t)))
        {
            if let Some(splits) = data
                .splits
                .get_mut(&splits_key(space.space_id(), tab.tab_id()))
                && now.saturating_sub(splits.seen) >= TOUCH_SECONDS
            {
                splits.seen = now;
                changed = true;
            }
        }
        for pane in machine.panes() {
            if let Some(entry) = self.data.panes.get_mut(&pane.key())
                && now.saturating_sub(entry.seen) >= TOUCH_SECONDS
            {
                entry.seen = now;
                changed = true;
            }
        }
        self.dirty = before_dirty || changed;
        changed
    }

    /// The colour slot of a space.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the space id.
    ///
    /// # Returns
    /// A number from 0 to `COLOUR_SLOTS - 1`; 0 for the home space and for a space not known yet.
    pub fn colour_slot(&self, machine: &str, space: &str) -> usize {
        self.data
            .machines
            .get(machine)
            .and_then(|m| m.spaces.get(space))
            .and_then(|s| s.colour)
            .map_or(0, usize::from)
            .min(COLOUR_SLOTS - 1)
    }

    // ----- order, mode, fold ---------------------------------------------------------------------------------------

    /// The order of the space cards of a machine.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `present`: the space ids now, in the core's order.
    pub fn space_order(&self, machine: &str, present: &[String]) -> Vec<String> {
        let saved = self
            .data
            .machines
            .get(machine)
            .map(|m| m.space_order.as_slice())
            .unwrap_or_default();
        ordered(present, saved)
    }

    /// Saves the order of the space cards of a machine.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `order`: every space id in the order the person wants.
    pub fn set_space_order(&mut self, machine: &str, order: Vec<String>) {
        if self.machine_mut(machine).space_order != order {
            self.machine_mut(machine).space_order = order;
            self.dirty = true;
        }
    }

    /// The order of the tab groups inside a space's card.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the space id.
    /// - `present`: the tab ids now, in the core's order.
    pub fn tab_order(&self, machine: &str, space: &str, present: &[String]) -> Vec<String> {
        let saved = self
            .data
            .machines
            .get(machine)
            .and_then(|m| m.spaces.get(space))
            .map(|s| s.tab_order.as_slice())
            .unwrap_or_default();
        ordered(present, saved)
    }

    /// Saves the order of the tab groups inside a space's card.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the space id.
    /// - `order`: every tab id in the order the person wants.
    /// - `now`: unix seconds now.
    pub fn set_tab_order(&mut self, machine: &str, space: &str, order: Vec<String>, now: u64) {
        let entry = self.space_mut(machine, space);
        if entry.tab_order != order {
            entry.tab_order = order;
            entry.seen = now;
            self.dirty = true;
        }
    }

    /// How the space list of a machine is arranged.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    pub fn mode(&self, machine: &str) -> Mode {
        self.data
            .machines
            .get(machine)
            .map_or(Mode::Tree, |m| m.mode)
    }

    /// Chooses how the space list of a machine is arranged.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `mode`: the arrangement.
    pub fn set_mode(&mut self, machine: &str, mode: Mode) {
        if self.mode(machine) != mode {
            self.machine_mut(machine).mode = mode;
            self.dirty = true;
        }
    }

    /// Whether the cards of a machine are folded.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    pub fn fold(&self, machine: &str) -> bool {
        self.data.machines.get(machine).is_some_and(|m| m.fold)
    }

    // ----- the choice of the last time ------------------------------------------------------------------------------

    /// What was chosen when the window was last used.
    ///
    /// # Returns
    /// The remembered choice, or `None` when none was kept.
    // TEST:store::tests[the_last_choice_is_kept_and_written_only_when_it_changes]
    pub fn choice(&self) -> Option<&Remembered> {
        self.data.last.as_ref()
    }

    /// Keeps the choice that is on show now.
    ///
    /// # Parameters
    /// - `choice`: the choice to keep.
    ///
    /// # Returns
    /// Whether it differed from what was kept (only then the file has to be written).
    // TEST:store::tests[the_last_choice_is_kept_and_written_only_when_it_changes]
    pub fn remember_choice(&mut self, choice: Remembered) -> bool {
        if self.data.last.as_ref() == Some(&choice) {
            return false;
        }
        self.data.last = Some(choice);
        self.dirty = true;
        true
    }

    /// Folds or unfolds the cards of a machine.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `fold`: whether the cards are folded.
    pub fn set_fold(&mut self, machine: &str, fold: bool) {
        if self.fold(machine) != fold {
            self.machine_mut(machine).fold = fold;
            self.dirty = true;
        }
    }

    // ----- machine pictures and groups -----------------------------------------------------------------------------

    /// The picture a machine wears.
    ///
    /// # Parameters
    /// - `machine`: its key (`""` for this computer).
    ///
    /// # Returns
    /// One of `groups::EMOJI`, or `None` for the automatic round badge (also for a hand-edited value that is not listed).
    pub fn emoji(&self, machine: &str) -> Option<&'static str> {
        normalized_emoji(self.data.machines.get(machine)?.emoji.as_deref()?)
    }

    /// Gives a machine a picture, or takes it away. Shared like the machine's name (see [`Store::set_machine_alias`]).
    ///
    /// # Parameters
    /// - `machine`: its key (`""` for this computer).
    /// - `emoji`: one of `groups::EMOJI`, or `None` (or anything else) for the automatic badge.
    // TEST:store::tests[a_machine_picture_is_kept_only_when_listed]
    pub fn set_emoji(&mut self, machine: &str, emoji: Option<&str>) {
        let emoji = emoji.and_then(normalized_emoji);
        if self.emoji(machine) != emoji {
            self.machine_mut(machine).emoji = emoji.map(str::to_owned);
            self.dirty = true;
        }
    }

    /// The groups the person made, in their order (without the built-in group).
    pub fn groups(&self) -> &[Group] {
        &self.data.groups
    }

    /// One group, the built-in one included.
    ///
    /// # Parameters
    /// - `id`: the group's id.
    ///
    /// # Returns
    /// The group; the built-in group has no members here (they are the machine list, see [`Store::visible_groups`]).
    pub fn group(&self, id: &str) -> Option<Group> {
        if id == ALL_ID {
            return Some(Group::all(Vec::new(), self.data.all_listing.clone()));
        }
        self.data.groups.iter().find(|g| g.id == id).cloned()
    }

    /// The groups to show: the built-in group of all machines first (as soon as there is a machine), then the person's own
    /// groups in their order. A group shows only the machines that are present now, and a group none of whose machines is
    /// present is left out of the picture (it is kept in the file, because the world can be empty for a moment).
    ///
    /// # Parameters
    /// - `present`: the keys of the machines of the world now, in the machine list's order.
    // TEST:store::tests[the_built_in_group_comes_first_and_a_group_shows_only_present_machines]
    pub fn visible_groups(&self, present: &[String]) -> Vec<Group> {
        let mut out = Vec::new();
        if !present.is_empty() {
            out.push(Group::all(present.to_vec(), self.data.all_listing.clone()));
        }
        for group in &self.data.groups {
            let machines: Vec<String> = group
                .machines
                .iter()
                .filter(|m| present.contains(m))
                .cloned()
                .collect();
            if !machines.is_empty() {
                out.push(Group {
                    machines,
                    ..group.clone()
                });
            }
        }
        out
    }

    /// Makes a group.
    ///
    /// # Parameters
    /// - `name`: what the person typed (trimmed and cut like an alias).
    /// - `machines`: the keys of its machines, in the order chosen; repeated keys are kept once.
    ///
    /// # Returns
    /// The new group's id, or `None` when the name is empty or no machine is given (a group needs both).
    // TEST:store::tests[a_group_needs_a_name_and_a_machine, groups_are_added_edited_and_removed]
    pub fn add_group(&mut self, name: &str, machines: &[String]) -> Option<String> {
        let name = clean_alias(name)?;
        let machines = unique(machines);
        if machines.is_empty() {
            return None;
        }
        // One more than the highest number in use, so the id never clashes with a group that exists.
        let next = self
            .data
            .groups
            .iter()
            .filter_map(|g| g.id.strip_prefix('g')?.parse::<u64>().ok())
            .max()
            .unwrap_or(0)
            + 1;
        let id = format!("g{next}");
        self.data.groups.push(Group {
            id: id.clone(),
            name,
            machines,
            listing: GroupListing::default(),
        });
        self.dirty = true;
        Some(id)
    }

    /// Changes a group's name and machines. The places of the cards of machines that left the group are forgotten.
    ///
    /// # Parameters
    /// - `id`: the group's id (the built-in group cannot be edited).
    /// - `name`: the new name.
    /// - `machines`: the new machines, in the order chosen.
    ///
    /// # Returns
    /// `true` when the group exists and the new name and machines are valid (the group is then as given).
    pub fn edit_group(&mut self, id: &str, name: &str, machines: &[String]) -> bool {
        let (Some(name), machines) = (clean_alias(name), unique(machines)) else {
            return false;
        };
        if machines.is_empty() {
            return false;
        }
        let Some(group) = self.data.groups.iter_mut().find(|g| g.id == id) else {
            return false;
        };
        let changed = group.name != name || group.machines != machines;
        group.name = name;
        group.machines = machines;
        let dropped = group.listing.keep_only(&group.machines);
        if changed || dropped {
            self.dirty = true;
        }
        true
    }

    /// Deletes a group (the machines in it stay).
    ///
    /// # Parameters
    /// - `id`: the group's id (the built-in group cannot be deleted).
    ///
    /// # Returns
    /// `true` when a group was deleted.
    pub fn remove_group(&mut self, id: &str) -> bool {
        let before = self.data.groups.len();
        self.data.groups.retain(|g| g.id != id);
        let removed = before != self.data.groups.len();
        if removed {
            self.dirty = true;
        }
        removed
    }

    /// How a group lists its spaces (the built-in group keeps its own listing).
    ///
    /// # Parameters
    /// - `id`: the group's id.
    pub fn listing(&self, id: &str) -> GroupListing {
        if id == ALL_ID {
            return self.data.all_listing.clone();
        }
        self.data
            .groups
            .iter()
            .find(|g| g.id == id)
            .map(|g| g.listing.clone())
            .unwrap_or_default()
    }

    /// Changes a group's listing through a closure (list kind, fold switch, order of cards); marks the file changed when it did.
    ///
    /// # Parameters
    /// - `id`: the group's id.
    /// - `change`: what to do with the listing; returns `true` when it changed something.
    ///
    /// # Returns
    /// `true` when the listing changed.
    // TEST:store::tests[a_groups_listing_is_kept_apart_from_the_machines_and_the_built_in_one_has_its_own]
    pub fn change_listing(
        &mut self,
        id: &str,
        change: impl FnOnce(&mut GroupListing) -> bool,
    ) -> bool {
        let listing = if id == ALL_ID {
            Some(&mut self.data.all_listing)
        } else {
            self.data
                .groups
                .iter_mut()
                .find(|g| g.id == id)
                .map(|g| &mut g.listing)
        };
        let changed = listing.is_some_and(change);
        if changed {
            self.dirty = true;
        }
        changed
    }

    // ----- worktree base, split layout -----------------------------------------------------------------------------

    /// The branch a worktree made by Dogr was made from.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the worktree's space id.
    pub fn base(&self, machine: &str, space: &str) -> Option<&str> {
        self.data
            .machines
            .get(machine)?
            .spaces
            .get(space)?
            .base
            .as_deref()
    }

    /// Remembers the branch a worktree was made from.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the worktree's space id.
    /// - `base`: the branch name.
    /// - `now`: unix seconds now.
    pub fn set_base(&mut self, machine: &str, space: &str, base: &str, now: u64) {
        let base = base.trim().to_owned();
        if self.base(machine, space) != Some(base.as_str()) {
            let entry = self.space_mut(machine, space);
            entry.base = (!base.is_empty()).then_some(base);
            entry.seen = now;
            self.dirty = true;
        }
    }

    /// The space a worktree was made or opened from.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the worktree's space id.
    ///
    /// # Returns
    /// The id of the space whose menu made or opened it, or `None` for a worktree made elsewhere (then it hangs inside the
    /// first card of its repository).
    // TEST:store::tests[a_worktrees_parent_is_kept_and_written_only_when_it_changes]
    pub fn parent(&self, machine: &str, space: &str) -> Option<&str> {
        self.data
            .machines
            .get(machine)?
            .spaces
            .get(space)?
            .parent
            .as_deref()
    }

    /// Remembers the space a worktree was made or opened from, so that it hangs inside that card.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the worktree's space id.
    /// - `parent`: the space whose menu made or opened it; one equal to `space` is ignored.
    /// - `now`: unix seconds now.
    ///
    /// # Returns
    /// Whether it differed from what was kept (only then the file has to be written).
    // TEST:store::tests[a_worktrees_parent_is_kept_and_written_only_when_it_changes]
    pub fn set_parent(&mut self, machine: &str, space: &str, parent: &str, now: u64) -> bool {
        if parent.is_empty() || parent == space || self.parent(machine, space) == Some(parent) {
            return false;
        }
        let entry = self.space_mut(machine, space);
        entry.parent = Some(parent.to_owned());
        entry.seen = now;
        self.dirty = true;
        true
    }

    /// What was last seen of a space's folder while it was a linked worktree (see [`SpaceData::worktree`]).
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the space id.
    // TEST:store::tests[a_worktree_memory_is_kept_and_written_only_when_it_changes]
    pub fn worktree_memory(&self, machine: &str, space: &str) -> Option<&WorktreeMemory> {
        self.data
            .machines
            .get(machine)?
            .spaces
            .get(space)?
            .worktree
            .as_ref()
    }

    /// Remembers what git said about a space's folder while it was a linked worktree, or forgets it (the folder is not
    /// one now).
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the space id.
    /// - `memory`: what to keep, or `None` to forget.
    /// - `now`: unix seconds now (a kept entry counts as seen, so it is not deleted as old).
    ///
    /// # Returns
    /// Whether it differed from what was kept (only then the file has to be written).
    // TEST:store::tests[a_worktree_memory_is_kept_and_written_only_when_it_changes]
    pub fn set_worktree_memory(
        &mut self,
        machine: &str,
        space: &str,
        memory: Option<WorktreeMemory>,
        now: u64,
    ) -> bool {
        if self.worktree_memory(machine, space) == memory.as_ref() {
            return false;
        }
        match memory {
            // Forgetting must not make an entry that is not there.
            None => {
                if let Some(entry) = self
                    .data
                    .machines
                    .get_mut(machine)
                    .and_then(|m| m.spaces.get_mut(space))
                {
                    entry.worktree = None;
                }
            }
            Some(memory) => {
                let entry = self.space_mut(machine, space);
                entry.worktree = Some(memory);
                entry.seen = now;
            }
        }
        self.dirty = true;
        true
    }

    /// Whether a card of a machine is kept without a terminal (see [`SpaceData::hollow`]).
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the card's space id.
    ///
    /// # Returns
    /// `true` when the card is remembered as kept.
    // TEST:store::tests[a_hollow_card_is_kept_and_written_only_when_it_changes]
    pub fn is_hollow(&self, machine: &str, space: &str) -> bool {
        self.data
            .machines
            .get(machine)
            .and_then(|m| m.spaces.get(space))
            .is_some_and(|s| s.hollow.is_some())
    }

    /// The cards of a machine that are kept without a terminal (see [`SpaceData::hollow`]).
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    ///
    /// # Returns
    /// The space id and the folder of each, in id order.
    // TEST:store::tests[a_hollow_card_is_kept_and_written_only_when_it_changes]
    pub fn hollow_spaces(&self, machine: &str) -> Vec<(String, String)> {
        self.data
            .machines
            .get(machine)
            .into_iter()
            .flat_map(|m| m.spaces.iter())
            .filter_map(|(id, s)| s.hollow.as_ref().map(|f| (id.clone(), f.clone())))
            .collect()
    }

    /// Remembers that a card is kept without a terminal, or forgets it.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the card's space id.
    /// - `folder`: the card's folder to remember, or `None` to forget the card (an empty folder is the same as `None`).
    /// - `now`: unix seconds now (a kept card counts as seen, so the entry is not deleted as old).
    ///
    /// # Returns
    /// Whether it differed from what was kept (only then the file has to be written).
    // TEST:store::tests[a_hollow_card_is_kept_and_written_only_when_it_changes]
    pub fn set_hollow(
        &mut self,
        machine: &str,
        space: &str,
        folder: Option<&str>,
        now: u64,
    ) -> bool {
        let folder = folder.filter(|f| !f.is_empty());
        let kept = self
            .data
            .machines
            .get(machine)
            .and_then(|m| m.spaces.get(space))
            .and_then(|s| s.hollow.as_deref());
        if kept == folder {
            return false;
        }
        // Forgetting must not make an entry that is not there.
        if folder.is_none() {
            if let Some(entry) = self
                .data
                .machines
                .get_mut(machine)
                .and_then(|m| m.spaces.get_mut(space))
            {
                entry.hollow = None;
            }
        } else {
            let entry = self.space_mut(machine, space);
            entry.hollow = folder.map(str::to_owned);
            entry.seen = now;
        }
        self.dirty = true;
        true
    }

    /// How often each coding agent was started from the "add to workspace" menu (see [`Data::agent_uses`]).
    ///
    /// # Returns
    /// The counts by agent key; an agent never started is not in the map.
    // TEST:store::tests[agent_uses_are_counted_and_kept]
    pub fn agent_uses(&self) -> &BTreeMap<String, u64> {
        &self.data.agent_uses
    }

    /// Counts one start of a coding agent.
    ///
    /// # Parameters
    /// - `key`: the agent's table key; an empty one is ignored.
    ///
    /// # Returns
    /// Whether a count was added (only then the file has to be written).
    // TEST:store::tests[agent_uses_are_counted_and_kept]
    pub fn count_agent_use(&mut self, key: &str) -> bool {
        if key.is_empty() {
            return false;
        }
        let count = self.data.agent_uses.entry(key.to_owned()).or_default();
        // Saturating: a count can never wrap round to zero and drop the agent to the bottom of the menu.
        *count = count.saturating_add(1);
        self.dirty = true;
        true
    }

    /// The folders of the workspaces that were closed on a machine (see [`MachineData::closed`]).
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    ///
    /// # Returns
    /// The folders, the latest closed first; empty when none is kept.
    // TEST:store::tests[closed_folders_are_kept_latest_first_and_written_only_when_they_change]
    pub fn closed_folders(&self, machine: &str) -> &[String] {
        self.data
            .machines
            .get(machine)
            .map_or(&[], |m| m.closed.as_slice())
    }

    /// Remembers the folders of workspaces that were just closed, and forgets the ones that are open again.
    ///
    /// The new folders go to the front (a folder that was already kept moves up, so it is there once); a folder in
    /// `open` is taken out, whether it was kept before or is new (a machine that came back after a break reports every
    /// workspace as "left" and "open" at once, and only the open mark is true); the list is cut to [`CLOSED_KEEP`].
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `closed`: the folders of the workspaces that left the world just now (any order, may repeat).
    /// - `open`: the folders that workspaces are in now.
    ///
    /// # Returns
    /// Whether the kept list changed (only then the file has to be written).
    // TEST:store::tests[closed_folders_are_kept_latest_first_and_written_only_when_they_change]
    pub fn update_closed(&mut self, machine: &str, closed: &[String], open: &[String]) -> bool {
        let kept = self.closed_folders(machine);
        let mut next: Vec<String> = Vec::with_capacity(closed.len() + kept.len());
        for folder in closed.iter().chain(kept) {
            if !folder.is_empty() && !open.contains(folder) && !next.contains(folder) {
                next.push(folder.clone());
            }
        }
        next.truncate(CLOSED_KEEP);
        if next == kept {
            return false;
        }
        // An empty list must not make an entry for a machine that has none.
        if next.is_empty() {
            if let Some(entry) = self.data.machines.get_mut(machine) {
                entry.closed.clear();
            }
        } else {
            self.data
                .machines
                .entry(machine.to_owned())
                .or_default()
                .closed = next;
        }
        self.dirty = true;
        true
    }

    /// The pane that was chosen last among a card's panes, if any.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the card's space id.
    ///
    /// # Returns
    /// The pane's address, or `None` when none was chosen yet (or the card is new).
    // TEST:store::tests[the_last_chosen_pane_of_a_card_is_kept_and_written_only_when_it_changes]
    pub fn last_pane(&self, machine: &str, space: &str) -> Option<&str> {
        self.data
            .machines
            .get(machine)?
            .spaces
            .get(space)?
            .last_pane
            .as_deref()
    }

    /// Remembers the pane that was chosen last among a card's panes.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the card's space id.
    /// - `pane`: the pane's address; an empty one is ignored.
    /// - `now`: unix seconds now.
    ///
    /// # Returns
    /// Whether it differed from what was kept (only then the file has to be written).
    // TEST:store::tests[the_last_chosen_pane_of_a_card_is_kept_and_written_only_when_it_changes]
    pub fn set_last_pane(&mut self, machine: &str, space: &str, pane: &str, now: u64) -> bool {
        if pane.is_empty() || self.last_pane(machine, space) == Some(pane) {
            return false;
        }
        let entry = self.space_mut(machine, space);
        entry.last_pane = Some(pane.to_owned());
        entry.seen = now;
        self.dirty = true;
        true
    }

    /// Whether the person gave a space a commander (see [`SpaceData::commander`]).
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the space's id.
    // TEST:store::tests[the_commander_of_a_space_is_kept_until_it_is_removed]
    pub fn has_commander(&self, machine: &str, space: &str) -> bool {
        self.data
            .machines
            .get(machine)
            .and_then(|m| m.spaces.get(space))
            .is_some_and(|s| s.commander)
    }

    /// Gives a space a commander, or takes it away.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the space's id.
    /// - `on`: whether the space has one from now on.
    /// - `now`: unix seconds now.
    ///
    /// # Returns
    /// Whether something changed.
    // TEST:store::tests[the_commander_of_a_space_is_kept_until_it_is_removed]
    pub fn set_commander(&mut self, machine: &str, space: &str, on: bool, now: u64) -> bool {
        if self.has_commander(machine, space) == on {
            return false;
        }
        // Taking away is only reached for an entry that is there, so this makes none for nothing.
        let entry = self.space_mut(machine, space);
        entry.commander = on;
        entry.seen = now;
        self.dirty = true;
        true
    }

    /// Whether the agents that the commander of a space directs send notifications of their own (see
    /// [`SpaceData::agents_notify`]).
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the id of the commander's space.
    // TEST:store::tests[the_agents_of_a_commander_are_quiet_until_the_person_wants_them]
    pub fn agents_notify(&self, machine: &str, space: &str) -> bool {
        self.data
            .machines
            .get(machine)
            .and_then(|m| m.spaces.get(space))
            .is_some_and(|s| s.agents_notify)
    }

    /// Lets the agents that the commander of a space directs send notifications of their own, or not.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the id of the commander's space.
    /// - `on`: whether they send them from now on.
    /// - `now`: unix seconds now.
    ///
    /// # Returns
    /// Whether something changed.
    // TEST:store::tests[the_agents_of_a_commander_are_quiet_until_the_person_wants_them]
    pub fn set_agents_notify(&mut self, machine: &str, space: &str, on: bool, now: u64) -> bool {
        if self.agents_notify(machine, space) == on {
            return false;
        }
        let entry = self.space_mut(machine, space);
        entry.agents_notify = on;
        entry.seen = now;
        self.dirty = true;
        true
    }

    /// Moves a tab group to the front of its card; the others keep their order. The commander sits in the first one.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the space's id.
    /// - `tab`: the key of the tab group ([`crate::workspaces::tab_key`]); it need not be in the world yet.
    /// - `now`: unix seconds now.
    // TEST:store::tests[a_tab_is_put_first_without_losing_the_others]
    pub fn put_tab_first(&mut self, machine: &str, space: &str, tab: String, now: u64) {
        let entry = self.space_mut(machine, space);
        entry.tab_order.retain(|key| *key != tab);
        entry.tab_order.insert(0, tab);
        entry.seen = now;
        self.dirty = true;
    }

    /// The folder the person gave a workspace, if any.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the space's id.
    ///
    /// # Returns
    /// The folder that replaces the core's, or `None` when the core's own is used.
    // TEST:store::tests[a_workspaces_own_folder_is_kept_and_written_only_when_it_changes]
    pub fn folder_override(&self, machine: &str, space: &str) -> Option<&str> {
        self.data
            .machines
            .get(machine)?
            .spaces
            .get(space)?
            .folder
            .as_deref()
    }

    /// Keeps (or, with `None`, forgets) the folder the person gave a workspace.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the space's id.
    /// - `folder`: the folder, or `None` (and an empty text) to go back to the core's own.
    /// - `now`: unix seconds now.
    ///
    /// # Returns
    /// Whether it differed from what was kept (only then the file has to be written).
    // TEST:store::tests[a_workspaces_own_folder_is_kept_and_written_only_when_it_changes]
    pub fn set_folder_override(
        &mut self,
        machine: &str,
        space: &str,
        folder: Option<&str>,
        now: u64,
    ) -> bool {
        let folder = folder.filter(|f| !f.is_empty());
        if self.folder_override(machine, space) == folder {
            return false;
        }
        let entry = self.space_mut(machine, space);
        entry.folder = folder.map(str::to_owned);
        entry.seen = now;
        self.dirty = true;
        true
    }

    /// The split layout of a tab.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `tab`: the tab's key, see [`splits_key`].
    pub fn splits(&self, machine: &str, tab: &str) -> Option<&SplitNode> {
        self.data
            .machines
            .get(machine)?
            .splits
            .get(tab)
            .map(|s| &s.tree)
    }

    /// Saves the split layout of a tab; `None` removes it (the tab is a single pane again).
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `tab`: the tab's key, see [`splits_key`].
    /// - `tree`: the layout, or `None`.
    /// - `now`: unix seconds now.
    pub fn set_splits(&mut self, machine: &str, tab: &str, tree: Option<SplitNode>, now: u64) {
        match tree {
            Some(tree) => {
                if self.splits(machine, tab) != Some(&tree) {
                    self.machine_mut(machine)
                        .splits
                        .insert(tab.to_owned(), TabSplits { tree, seen: now });
                    self.dirty = true;
                }
            }
            None => {
                if self.machine_mut(machine).splits.remove(tab).is_some() {
                    self.dirty = true;
                }
            }
        }
    }

    // ----- cleaning ------------------------------------------------------------------------------------------------

    /// Deletes what was not seen for [`LIFE_SECONDS`]: spaces, split layouts and panes, and the ids of deleted spaces in
    /// the order lists. A machine left with nothing is deleted too.
    ///
    /// # Parameters
    /// - `now`: unix seconds now.
    ///
    /// # Returns
    /// `true` when something was deleted.
    // TEST:store::tests[old_entries_are_deleted_when_the_file_is_read, a_machine_left_with_nothing_is_deleted]
    pub fn gc(&mut self, now: u64) -> bool {
        let stale = |seen: u64| now.saturating_sub(seen) > LIFE_SECONDS;
        let mut changed = false;
        let panes = self.data.panes.len();
        self.data.panes.retain(|_, p| !stale(p.seen));
        changed |= panes != self.data.panes.len();
        for machine in self.data.machines.values_mut() {
            let (spaces, splits) = (machine.spaces.len(), machine.splits.len());
            machine.spaces.retain(|_, s| !stale(s.seen));
            machine.splits.retain(|_, s| !stale(s.seen));
            if spaces != machine.spaces.len() || splits != machine.splits.len() {
                changed = true;
                // Copied out first: the spaces are changed in the loop below.
                let alive: Vec<String> = machine.spaces.keys().cloned().collect();
                machine.space_order.retain(|id| alive.contains(id));
            }
        }
        let machines = self.data.machines.len();
        self.data
            .machines
            .retain(|_, m| *m != MachineData::default());
        changed |= machines != self.data.machines.len();
        if changed {
            self.dirty = true;
        }
        changed
    }

    /// Forgets everything kept for a machine that was removed.
    ///
    /// # Parameters
    /// - `machine`: its key (an empty key is no machine and nothing happens; the window never removes this computer).
    // TEST:store::layout::tests[forgetting_a_route_does_not_clear_the_remote_layout]
    pub fn forget_machine(&mut self, machine: &str) {
        if machine.is_empty() {
            return;
        }
        // Forget only the local route and cache; other clients still own the shared document.
        self.forget_layout_route(machine);
        let panes = self.data.panes.len();
        self.data
            .panes
            .retain(|pane, _| !crate::identity::belongs_to(pane, machine));
        let removed = self.data.machines.remove(machine).is_some();
        // The machine leaves every group, a group left with no machine is deleted, and the places of its cards are forgotten.
        let mut grouped = self.data.all_listing.forget(machine);
        for group in &mut self.data.groups {
            let members = group.machines.len();
            group.machines.retain(|m| m != machine);
            grouped |= members != group.machines.len();
            grouped |= group.listing.forget(machine);
        }
        let groups = self.data.groups.len();
        self.data.groups.retain(|g| !g.machines.is_empty());
        grouped |= groups != self.data.groups.len();
        if removed || grouped || panes != self.data.panes.len() {
            self.dirty = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ALIAS_LIMIT, CLOSED_KEEP, CORES_VERSION, DGRN_VERSION, FILE, LIFE_SECONDS, Mode,
        REX_VERSION, SplitDir, SplitNode, Store, V1_COPY, V2_COPY, V3_COPY, V4_COPY, VERSION,
        WorktreeMemory, ordered, splits_key,
    };
    use crate::dgrn_hosts::DgrnHost;
    use crate::model::Remembered;
    use crate::rex_hosts::{Endpoint, RexHost, Seen};
    use crate::testing as t;
    use dogr_hc::facts::AgentStatus;
    use dogr_shell::{Machine, Pane};
    use std::path::PathBuf;

    /// A scratch folder that removes itself.
    struct Scratch(PathBuf);

    impl Scratch {
        /// Makes an empty folder with a name no other test uses.
        fn new(name: &str) -> Scratch {
            let dir =
                std::env::temp_dir().join(format!("dogr-store-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Scratch(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Seven days and a second more than `LIFE_SECONDS` after time 1000.
    const LATE: u64 = 1000 + LIFE_SECONDS + 1;

    /// The key of this computer in the tests that read a machine of the world.
    fn this() -> String {
        t::machine_key("this")
    }

    /// A pane with an address.
    fn pane(address: &str) -> Pane {
        t::pane("this", address, "shell", AgentStatus::Unknown, "/x")
    }

    /// A machine whose spaces have the given ids and names; each space has one tab `<id>-t` with one pane `t<n>`.
    fn machine(name: Option<&str>, spaces: &[(&str, &str)]) -> Machine {
        let spaces = spaces
            .iter()
            .enumerate()
            .map(|(n, (id, label))| {
                let mut space = t::space(
                    id,
                    "",
                    vec![t::tab(&format!("{id}-t"), vec![pane(&format!("t{n}"))])],
                );
                space.label = (*label).to_owned();
                space
            })
            .collect();
        match name {
            None => t::machine("this", spaces),
            Some(name) => t::machine_on(name, spaces),
        }
    }

    /// The colour slots of the spaces in order.
    fn colours(store: &Store, ids: &[&str]) -> Vec<usize> {
        ids.iter()
            .map(|id| store.colour_slot(&this(), id))
            .collect()
    }

    #[test]
    fn a_missing_file_gives_an_empty_store() {
        let dir = Scratch::new("missing");
        let loaded = Store::load(Some(&dir.0), 1000);
        assert!(loaded.problem.is_none());
        assert_eq!(loaded.store.data().version, VERSION);
        assert!(loaded.store.data().machines.is_empty());
        assert!(!loaded.store.is_dirty());
        // No folder at all keeps everything in memory.
        let mut memory = Store::load(None, 1000).store;
        memory.set_machine_alias("", "Home");
        assert!(memory.flush().is_ok());
    }

    #[test]
    fn a_worktrees_parent_is_kept_and_written_only_when_it_changes() {
        let dir = Scratch::new("parent");
        let mut store = Store::empty(Some(dir.0.clone()));
        assert_eq!(store.parent("", "wt"), None);
        assert!(store.set_parent("", "wt", "sp2", 1000));
        store.flush().unwrap();
        // The same parent again, a space that is its own parent and an empty one change nothing.
        assert!(!store.set_parent("", "wt", "sp2", 1000));
        assert!(!store.set_parent("", "wt", "wt", 1000));
        assert!(!store.set_parent("", "wt", "", 1000));
        assert!(!store.is_dirty());
        // It comes back from the file, and another parent replaces it.
        let mut loaded = Store::load(Some(&dir.0), 1000).store;
        assert_eq!(loaded.parent("", "wt"), Some("sp2"));
        assert_eq!(loaded.parent("box", "wt"), None);
        assert!(loaded.set_parent("", "wt", "sp1", 1000));
        assert_eq!(loaded.parent("", "wt"), Some("sp1"));
    }

    #[test]
    fn a_worktree_memory_is_kept_and_written_only_when_it_changes() {
        let dir = Scratch::new("worktree-memory");
        let mut store = Store::empty(Some(dir.0.clone()));
        let memory = || WorktreeMemory {
            top: "/trees/fix".into(),
            git_dir: "/r/.git/worktrees/fix".into(),
            common_dir: "/r/.git".into(),
            branch: "fix".into(),
            detached: false,
        };
        assert_eq!(store.worktree_memory("", "wt"), None);
        // Forgetting what is not there changes nothing and makes no entry.
        assert!(!store.set_worktree_memory("", "wt", None, 1000));
        assert!(!store.is_dirty());
        assert!(store.set_worktree_memory("", "wt", Some(memory()), 1000));
        store.flush().unwrap();
        // The same answer again changes nothing, so a ten-second refresh does not write the file.
        assert!(!store.set_worktree_memory("", "wt", Some(memory()), 1000));
        assert!(!store.is_dirty());
        // It comes back from the file; another machine has none.
        let mut loaded = Store::load(Some(&dir.0), 1000).store;
        assert_eq!(loaded.worktree_memory("", "wt"), Some(&memory()));
        assert_eq!(loaded.worktree_memory("box", "wt"), None);
        // A new branch replaces it, and a folder that is no worktree any more forgets it.
        let mut moved = memory();
        moved.branch = "other".into();
        assert!(loaded.set_worktree_memory("", "wt", Some(moved.clone()), 1000));
        assert_eq!(loaded.worktree_memory("", "wt"), Some(&moved));
        assert!(loaded.set_worktree_memory("", "wt", None, 1000));
        assert_eq!(loaded.worktree_memory("", "wt"), None);
    }

    #[test]
    fn the_commander_of_a_space_is_kept_until_it_is_removed() {
        let dir = Scratch::new("commander");
        let mut store = Store::empty(Some(dir.0.clone()));
        // Taking away what was never there changes nothing and makes no entry.
        assert!(!store.set_commander("", "sp1", false, 1000));
        assert!(!store.is_dirty());
        assert!(store.set_commander("", "sp1", true, 1000));
        assert!(!store.set_commander("", "sp1", true, 1000));
        assert!(!store.has_commander("", "sp2") && !store.has_commander("box", "sp1"));
        store.flush().unwrap();
        let mut loaded = Store::load(Some(&dir.0), 1000).store;
        assert!(loaded.has_commander("", "sp1"));
        assert!(loaded.set_commander("", "sp1", false, 1000));
        assert!(!loaded.has_commander("", "sp1"));
    }

    #[test]
    fn the_agents_of_a_commander_are_quiet_until_the_person_wants_them() {
        let dir = Scratch::new("agents-notify");
        let mut store = Store::empty(Some(dir.0.clone()));
        assert!(!store.agents_notify("", "sp1"));
        assert!(!store.set_agents_notify("", "sp1", false, 1000));
        assert!(!store.is_dirty());
        assert!(store.set_agents_notify("", "sp1", true, 1000));
        store.flush().unwrap();
        let mut loaded = Store::load(Some(&dir.0), 1000).store;
        assert!(loaded.agents_notify("", "sp1") && !loaded.agents_notify("box", "sp1"));
        assert!(loaded.set_agents_notify("", "sp1", false, 1000));
        assert!(!loaded.agents_notify("", "sp1"));
    }

    #[test]
    fn a_tab_is_put_first_without_losing_the_others() {
        let mut store = Store::empty(None);
        let keys = |of: &[&str]| of.iter().map(|k| (*k).to_owned()).collect::<Vec<_>>();
        store.set_tab_order("", "sp1", keys(&["tab:a", "worktree:w", "tab:b"]), 1000);
        store.put_tab_first("", "sp1", "tab:new".to_owned(), 1000);
        store.put_tab_first("", "sp1", "tab:b".to_owned(), 1000);
        let present = keys(&["tab:a", "tab:b", "tab:new", "worktree:w"]);
        assert_eq!(
            store.tab_order("", "sp1", &present),
            keys(&["tab:b", "tab:new", "tab:a", "worktree:w"])
        );
    }

    #[test]
    fn a_hollow_card_is_kept_and_written_only_when_it_changes() {
        let dir = Scratch::new("hollow");
        let mut store = Store::empty(Some(dir.0.clone()));
        assert!(store.hollow_spaces("").is_empty());
        // Forgetting what was never kept changes nothing and makes no entry.
        assert!(!store.set_hollow("", "sp1", None, 1000));
        assert!(!store.is_dirty());
        assert!(!store.is_hollow("", "sp1"));
        assert!(store.set_hollow("", "sp1", Some("/repo"), 1000));
        assert!(
            store.is_hollow("", "sp1")
                && !store.is_hollow("", "sp2")
                && !store.is_hollow("box", "sp1")
        );
        store.flush().unwrap();
        // The same folder again and an empty one for a card that is not kept change nothing.
        assert!(!store.set_hollow("", "sp1", Some("/repo"), 1000));
        assert!(!store.set_hollow("", "sp2", Some(""), 1000));
        assert!(!store.is_dirty());
        // It comes back from the file, per machine.
        let mut loaded = Store::load(Some(&dir.0), 1000).store;
        assert_eq!(
            loaded.hollow_spaces(""),
            vec![("sp1".to_owned(), "/repo".to_owned())]
        );
        assert!(loaded.hollow_spaces("box").is_empty());
        // A new folder replaces the old one, and `None` forgets the card.
        assert!(loaded.set_hollow("", "sp1", Some("/moved"), 1000));
        assert_eq!(
            loaded.hollow_spaces(""),
            vec![("sp1".to_owned(), "/moved".to_owned())]
        );
        assert!(loaded.set_hollow("", "sp1", None, 1000));
        assert!(loaded.hollow_spaces("").is_empty());
    }

    #[test]
    fn closed_folders_are_kept_latest_first_and_written_only_when_they_change() {
        let s = |x: &str| x.to_owned();
        let dir = Scratch::new("closed");
        let mut store = Store::empty(Some(dir.0.clone()));
        // Nothing closed, nothing open: nothing changes and no machine entry is made.
        assert!(!store.update_closed("", &[], &[]));
        assert!(!store.is_dirty());
        assert!(store.closed_folders("").is_empty());
        // Two folders closed in one world: both kept, in the order given.
        assert!(store.update_closed("", &[s("/a"), s("/b")], &[]));
        assert_eq!(store.closed_folders(""), ["/a", "/b"]);
        store.flush().unwrap();
        // The same again changes nothing, so the file is not written.
        assert!(!store.update_closed("", &[s("/a")], &[]));
        assert!(!store.update_closed("", &[], &[s("/elsewhere")]));
        assert!(!store.is_dirty());
        // A folder closed again moves to the front and is there once; empty folders are ignored.
        assert!(store.update_closed("", &[s("/b"), s("")], &[]));
        assert_eq!(store.closed_folders(""), ["/b", "/a"]);
        // A folder that is open again leaves the list, and one that is both "left" and "open" is not kept at all.
        assert!(store.update_closed("", &[s("/c")], &[s("/b"), s("/c")]));
        assert_eq!(store.closed_folders(""), ["/a"]);
        // The list is per machine and comes back from the file.
        assert!(store.update_closed("box", &[s("/m")], &[]));
        store.flush().unwrap();
        let mut loaded = Store::load(Some(&dir.0), 1000).store;
        assert_eq!(loaded.closed_folders(""), ["/a"]);
        assert_eq!(loaded.closed_folders("box"), ["/m"]);
        // It is not cleaned by age: a machine with only this list survives the usual cleaning.
        assert!(!loaded.gc(LATE));
        assert_eq!(loaded.closed_folders("box"), ["/m"]);
        // Only the latest `CLOSED_KEEP` stay.
        let many: Vec<String> = (0..CLOSED_KEEP + 5).map(|i| format!("/f{i}")).collect();
        assert!(loaded.update_closed("", &many, &[]));
        assert_eq!(loaded.closed_folders("").len(), CLOSED_KEEP);
        assert_eq!(loaded.closed_folders("")[0], "/f0");
        // Emptying the list leaves no empty entry behind.
        assert!(loaded.update_closed("box", &[], &[s("/m")]));
        assert!(loaded.closed_folders("box").is_empty());
        assert!(!loaded.update_closed("box", &[], &[]));
    }

    #[test]
    fn agent_uses_are_counted_and_kept() {
        let dir = Scratch::new("agent-uses");
        let mut store = Store::empty(Some(dir.0.clone()));
        assert!(store.agent_uses().is_empty());
        // An empty key is ignored and makes no entry.
        assert!(!store.count_agent_use(""));
        assert!(!store.is_dirty());
        // Every start adds one, and the file has to be written each time.
        assert!(store.count_agent_use("codex"));
        assert!(store.count_agent_use("codex"));
        assert!(store.count_agent_use("claude"));
        assert_eq!(store.agent_uses().get("codex"), Some(&2));
        assert_eq!(store.agent_uses().get("claude"), Some(&1));
        assert!(store.is_dirty());
        store.flush().unwrap();
        // The counts come back from the file and go on from there; the file format did not change.
        let mut loaded = Store::load(Some(&dir.0), 1000).store;
        assert_eq!(loaded.agent_uses().get("codex"), Some(&2));
        assert!(loaded.count_agent_use("codex"));
        assert_eq!(loaded.agent_uses().get("codex"), Some(&3));
        // A count can never wrap round to zero.
        loaded.data.agent_uses.insert("pi".to_owned(), u64::MAX);
        assert!(loaded.count_agent_use("pi"));
        assert_eq!(loaded.agent_uses().get("pi"), Some(&u64::MAX));
    }

    #[test]
    fn a_file_without_agent_counts_loads_and_writes_none() {
        let dir = Scratch::new("agent-uses-none");
        std::fs::write(
            dir.0.join(FILE),
            r#"{"version": 2, "machines": {"box": {"fold": true}}}"#,
        )
        .unwrap();
        let loaded = Store::load(Some(&dir.0), 1000);
        assert!(loaded.problem.is_none());
        let mut store = loaded.store;
        assert!(store.agent_uses().is_empty());
        // A change that is not about agents leaves the key out of the file (nobody who never used it sees a new key).
        store.set_fold("box", false);
        store.flush().unwrap();
        assert!(!read(&dir, FILE).contains("agent_uses"));
    }

    #[test]
    fn the_last_chosen_pane_of_a_card_is_kept_and_written_only_when_it_changes() {
        let dir = Scratch::new("last-pane");
        let mut store = Store::empty(Some(dir.0.clone()));
        assert_eq!(store.last_pane("", "sp"), None);
        // An empty address is ignored and makes no entry.
        assert!(!store.set_last_pane("", "sp", "", 1000));
        assert!(!store.is_dirty());
        assert!(store.set_last_pane("", "sp", "t3", 1000));
        store.flush().unwrap();
        // The same pane again changes nothing.
        assert!(!store.set_last_pane("", "sp", "t3", 1000));
        assert!(!store.is_dirty());
        // It comes back from the file, is per machine, and another pane replaces it.
        let mut loaded = Store::load(Some(&dir.0), 1000).store;
        assert_eq!(loaded.last_pane("", "sp"), Some("t3"));
        assert_eq!(loaded.last_pane("box", "sp"), None);
        assert!(loaded.set_last_pane("", "sp", "t4", 1000));
        assert_eq!(loaded.last_pane("", "sp"), Some("t4"));
    }

    #[test]
    fn a_workspaces_own_folder_is_kept_and_written_only_when_it_changes() {
        let dir = Scratch::new("own-folder");
        let mut store = Store::empty(Some(dir.0.clone()));
        assert_eq!(store.folder_override("", "sp"), None);
        // Going back to the core's folder when there is no own one changes nothing and makes no entry.
        assert!(!store.set_folder_override("", "sp", None, 1000));
        assert!(!store.is_dirty());
        assert!(store.set_folder_override("", "sp", Some("/work/a"), 1000));
        store.flush().unwrap();
        assert!(!store.set_folder_override("", "sp", Some("/work/a"), 1000));
        assert!(!store.is_dirty());
        // It comes back from the file, for that machine and space only.
        let mut loaded = Store::load(Some(&dir.0), 1000).store;
        assert_eq!(loaded.folder_override("", "sp"), Some("/work/a"));
        assert_eq!(loaded.folder_override("box", "sp"), None);
        assert_eq!(loaded.folder_override("", "other"), None);
        // Another folder replaces it; `None` (or an empty text) takes it away again.
        assert!(loaded.set_folder_override("", "sp", Some("/work/b"), 1000));
        assert_eq!(loaded.folder_override("", "sp"), Some("/work/b"));
        assert!(loaded.set_folder_override("", "sp", Some(""), 1000));
        assert_eq!(loaded.folder_override("", "sp"), None);
    }

    #[test]
    fn the_last_choice_is_kept_and_written_only_when_it_changes() {
        let dir = Scratch::new("choice");
        let mut store = Store::empty(Some(dir.0.clone()));
        assert!(store.choice().is_none());
        let choice = Remembered {
            machine: Some("box".into()),
            space: Some("w1".into()),
            pane: Some("box/t3".into()),
            ..Remembered::default()
        };
        assert!(store.remember_choice(choice.clone()));
        store.flush().unwrap();
        // The same choice again changes nothing, so nothing is written.
        assert!(!store.remember_choice(choice.clone()));
        assert!(!store.is_dirty());
        // It comes back from the file; a file of an older build has no such key and loads without one.
        let loaded = Store::load(Some(&dir.0), 1000);
        assert_eq!(loaded.store.choice(), Some(&choice));
        std::fs::write(dir.0.join(FILE), format!("{{\"version\": {VERSION}}}")).unwrap();
        assert!(Store::load(Some(&dir.0), 1000).store.choice().is_none());
        // A new choice is a change.
        assert!(store.remember_choice(Remembered::default()));
        assert!(store.is_dirty());
    }

    #[test]
    fn save_then_load_gives_the_same_data() {
        let dir = Scratch::new("round");
        let mut store = Store::empty(Some(dir.0.clone()));
        store.set_machine_alias("box", "Build box");
        store.set_space_alias("box", "w1", "API", 1000);
        store.set_pane_alias("box/t3", "tests", 1000);
        store.set_base("", "w2", "main", 1000);
        store.set_mode("box", Mode::Urgency);
        store.set_fold("box", true);
        store.set_space_order("box", vec!["w2".into(), "w1".into()]);
        store.set_tab_order("box", "w1", vec!["b".into(), "a".into()], 1000);
        let tree = SplitNode::Split {
            dir: SplitDir::Right,
            ratio: 0.4,
            first: Box::new(SplitNode::Leaf { pane: "t1".into() }),
            second: Box::new(SplitNode::Split {
                dir: SplitDir::Down,
                ratio: 0.5,
                first: Box::new(SplitNode::Leaf { pane: "t2".into() }),
                second: Box::new(SplitNode::Leaf { pane: "t3".into() }),
            }),
        };
        store.set_splits("box", "tab-1", Some(tree), 1000);
        assert!(store.is_dirty());
        store.flush().unwrap();
        assert!(!store.is_dirty());
        // The file starts with the version and leaves no temporary file behind.
        let text = std::fs::read_to_string(dir.0.join(FILE)).unwrap();
        assert!(
            text.trim_start().starts_with("{\n  \"version\": 2"),
            "{text}"
        );
        let leftovers: Vec<_> = std::fs::read_dir(&dir.0)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(leftovers, vec![FILE.to_owned()]);
        let loaded = Store::load(Some(&dir.0), 1000);
        assert!(loaded.problem.is_none());
        assert_eq!(loaded.store.data(), store.data());
        assert_eq!(loaded.store.machine_alias("box"), Some("Build box"));
        assert_eq!(loaded.store.pane_alias("box/t3"), Some("tests"));
        assert_eq!(loaded.store.mode("box"), Mode::Urgency);
        assert!(loaded.store.fold("box"));
        assert_eq!(loaded.store.base("", "w2"), Some("main"));
    }

    #[test]
    fn nothing_is_written_when_nothing_changed() {
        let dir = Scratch::new("quiet");
        let mut store = Store::empty(Some(dir.0.clone()));
        store.flush().unwrap();
        assert!(
            !dir.0.join(FILE).exists(),
            "an unchanged store writes no file"
        );
        store.set_machine_alias("box", "A");
        store.flush().unwrap();
        // The same values again are not changes.
        store.set_machine_alias("box", "A");
        store.set_mode("box", Mode::Tree);
        store.set_fold("box", false);
        store.set_pane_alias("t9", "", 1000);
        assert!(!store.is_dirty());
    }

    #[test]
    fn a_broken_file_is_kept_and_an_empty_store_is_used() {
        let dir = Scratch::new("broken");
        std::fs::write(dir.0.join(FILE), "{ not json").unwrap();
        let loaded = Store::load(Some(&dir.0), 1000);
        assert!(loaded.problem.is_some());
        assert!(loaded.store.data().machines.is_empty());
        let kept = std::fs::read_to_string(dir.0.join(format!("{FILE}.broken"))).unwrap();
        assert_eq!(kept, "{ not json");
    }

    #[test]
    fn a_newer_file_is_kept_aside() {
        let dir = Scratch::new("newer");
        std::fs::write(dir.0.join(FILE), r#"{"version": 99, "machines": {}}"#).unwrap();
        let loaded = Store::load(Some(&dir.0), 1000);
        assert!(loaded.problem.as_deref().unwrap().contains("newer"));
        assert!(dir.0.join(format!("{FILE}.broken")).exists());
    }

    #[test]
    fn unknown_and_missing_keys_are_tolerated() {
        let dir = Scratch::new("tolerant");
        std::fs::write(
            dir.0.join(FILE),
            r#"{"version": 2, "future": true, "machines": {"box": {"alias": "B", "extra": 1}}}"#,
        )
        .unwrap();
        let loaded = Store::load(Some(&dir.0), 1000);
        assert!(loaded.problem.is_none());
        assert_eq!(loaded.store.machine_alias("box"), Some("B"));
        assert_eq!(loaded.store.mode("box"), Mode::Tree);
        // A file of the current format is not upgraded, so nothing is copied and nothing is waiting to be written.
        assert!(!dir.0.join(V1_COPY).exists());
        assert!(!loaded.store.is_dirty());
    }

    /// A saved file of format 1, as the old build wrote it: this computer (`""`) and a machine added as `box`.
    const FORMAT_1: &str = r#"{"version": 1, "machines": {"": {"alias": "Home", "spaces": {"sp-1": {"last_pane": "t7"}}}, "box": {"alias": "Box"}}, "panes": {"t7": {"alias": "seven"}}, "last": {"machine": "", "space": "sp-1", "pane": "t7"}}"#;

    #[test]
    fn a_file_of_format_1_is_upgraded_and_the_old_one_is_kept() {
        let dir = Scratch::new("format1");
        std::fs::write(dir.0.join(FILE), FORMAT_1).unwrap();
        let loaded = Store::load(Some(&dir.0), 1000);
        assert!(loaded.problem.is_none());
        let store = loaded.store;
        // The new format number, every key marked as not resolved yet, nothing lost.
        assert_eq!(store.data().version, VERSION);
        assert_eq!(store.machine_alias(""), None);
        assert_eq!(
            store.machine_alias(&crate::identity::legacy_machine_key("")),
            Some("Home")
        );
        assert_eq!(
            store.machine_alias(&crate::identity::legacy_machine_key("box")),
            Some("Box")
        );
        assert_eq!(
            store.data().last.as_ref().and_then(|l| l.machine.clone()),
            Some(crate::identity::legacy_machine_key(""))
        );
        // To be written in the new format at the next flush; the old file is beside it, byte for byte.
        assert!(store.is_dirty());
        assert_eq!(
            std::fs::read_to_string(dir.0.join(V1_COPY)).unwrap(),
            FORMAT_1
        );
    }

    #[test]
    fn the_old_copy_is_kept_once() {
        let dir = Scratch::new("format1-once");
        std::fs::write(dir.0.join(FILE), FORMAT_1).unwrap();
        let mut store = Store::load(Some(&dir.0), 1000).store;
        store.flush().unwrap();
        // The file now holds format 2; a second read does not upgrade again and does not touch the copy.
        let written = std::fs::read_to_string(dir.0.join(FILE)).unwrap();
        assert!(written.contains("\"version\": 2"));
        let again = Store::load(Some(&dir.0), 1000);
        assert!(again.problem.is_none());
        assert!(!again.store.is_dirty());
        assert_eq!(
            std::fs::read_to_string(dir.0.join(V1_COPY)).unwrap(),
            FORMAT_1
        );
        // A format 1 file that appears later (a build from before the migration wrote it) does not replace the first
        // copy: that one is the state before any upgrade.
        std::fs::write(dir.0.join(FILE), FORMAT_1.replace("Home", "Home2")).unwrap();
        let _ = Store::load(Some(&dir.0), 1000);
        assert_eq!(
            std::fs::read_to_string(dir.0.join(V1_COPY)).unwrap(),
            FORMAT_1
        );
    }

    /// A copy that is already there is the state before any upgrade: it is not replaced, and the upgrade goes on.
    // TEST:store::tests[an_existing_copy_is_never_overwritten]
    #[test]
    fn an_existing_copy_is_never_overwritten() {
        let dir = Scratch::new("format1-existing");
        std::fs::write(dir.0.join(V1_COPY), "first").unwrap();
        std::fs::write(dir.0.join(FILE), FORMAT_1).unwrap();
        let mut store = Store::load(Some(&dir.0), 1000).store;
        assert_eq!(
            std::fs::read_to_string(dir.0.join(V1_COPY)).unwrap(),
            "first"
        );
        // Nothing is held back: the copy is there, so the new file is written.
        store.flush().unwrap();
        assert!(
            std::fs::read_to_string(dir.0.join(FILE))
                .unwrap()
                .contains("\"version\": 2")
        );
    }

    /// When the copy cannot be written the file of format 1 is not replaced: the flush says so and tries the copy again,
    /// and the new file is written only after the copy exists, with the bytes that were read at the start.
    // TEST:store::tests[a_failed_copy_holds_back_the_new_file_until_it_works]
    #[cfg(unix)]
    #[test]
    fn a_failed_copy_holds_back_the_new_file_until_it_works() {
        use std::os::unix::fs::PermissionsExt;
        let dir = Scratch::new("format1-held");
        std::fs::write(dir.0.join(FILE), FORMAT_1).unwrap();
        // A folder nobody can add files to makes the copy fail (and the replacement of the file would fail too, so the
        // test also checks the error, not only the bytes).
        std::fs::set_permissions(&dir.0, std::fs::Permissions::from_mode(0o555)).unwrap();
        let loaded = Store::load(Some(&dir.0), 1000);
        let mut store = loaded.store;
        let held = store.flush();
        let kept = std::fs::read_to_string(dir.0.join(FILE)).unwrap();
        let copy_made = dir.0.join(V1_COPY).exists();
        std::fs::set_permissions(&dir.0, std::fs::Permissions::from_mode(0o755)).unwrap();
        if copy_made {
            // The account can write into a read-only folder (root): the case cannot be made here.
            return;
        }
        assert!(loaded.problem.is_none(), "the upgrade itself goes on");
        assert!(
            held.is_err(),
            "the flush must not pass over the missing copy"
        );
        assert_eq!(kept, FORMAT_1, "the old file must stay as it was");
        assert!(store.is_dirty(), "the change is still to be written");
        // The folder works again: the copy comes first, then the new file.
        store.flush().unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.0.join(V1_COPY)).unwrap(),
            FORMAT_1
        );
        assert!(
            std::fs::read_to_string(dir.0.join(FILE))
                .unwrap()
                .contains("\"version\": 2")
        );
        assert!(!store.is_dirty());
    }

    /// A file of format 2 with one thing in it the person made, as every build before Rex servers wrote it.
    const FORMAT_2: &str = r#"{"version": 2, "machines": {"local-core|c1": {"alias": "Home"}}}"#;

    /// A Rex server record for the tests.
    ///
    /// # Parameters
    /// - `id`: the record's id.
    fn rex_host(id: &str) -> RexHost {
        RexHost {
            id: id.to_owned(),
            name: "box".to_owned(),
            endpoint: Endpoint::Ssh {
                target: "box".to_owned(),
            },
            host_id: None,
        }
    }

    /// The text of a file of a scratch folder.
    fn read(dir: &Scratch, name: &str) -> String {
        std::fs::read_to_string(dir.0.join(name)).unwrap()
    }

    /// A person who never adds a Rex server keeps format 2 and is not touched; the first Rex server makes format 3, and
    /// the file from before is kept once beside it.
    // TEST:store::tests[the_first_rex_host_makes_format_3_and_keeps_the_format_2_file_once]
    #[test]
    fn the_first_rex_host_makes_format_3_and_keeps_the_format_2_file_once() {
        let dir = Scratch::new("rex-first");
        std::fs::write(dir.0.join(FILE), FORMAT_2).unwrap();
        let mut store = Store::load(Some(&dir.0), 1000).store;
        assert!(!store.is_dirty(), "reading a format 2 file changes nothing");
        store.flush().unwrap();
        assert_eq!(
            read(&dir, FILE),
            FORMAT_2,
            "nor does a flush without a change"
        );
        assert!(!dir.0.join(V2_COPY).exists());

        assert!(store.add_rex_host(rex_host("a1")));
        assert!(!store.add_rex_host(rex_host("a1")), "the same id twice");
        store.flush().unwrap();
        assert_eq!(read(&dir, V2_COPY), FORMAT_2);
        assert!(
            read(&dir, FILE)
                .trim_start()
                .starts_with("{\n  \"version\": 3")
        );

        // Read back: format 3, the server and what the person had made before.
        let again = Store::load(Some(&dir.0), 1000);
        assert!(again.problem.is_none());
        assert_eq!(again.store.data().version, REX_VERSION);
        assert_eq!(again.store.rex_hosts(), [rex_host("a1")]);
        assert_eq!(
            again.store.data().machines["local-core|c1"]
                .alias
                .as_deref(),
            Some("Home")
        );

        // The copy is made only when the file that is replaced is format 2. Take it away, add a second server and
        // write again: the file on disk is format 3 now, so no copy may come back.
        std::fs::remove_file(dir.0.join(V2_COPY)).unwrap();
        let mut store = again.store;
        assert!(store.add_rex_host(rex_host("b2")));
        store.flush().unwrap();
        assert!(!dir.0.join(V2_COPY).exists());
        assert_eq!(Store::load(Some(&dir.0), 1000).store.rex_hosts().len(), 2);
    }

    /// Removing the last Rex server gives the file back to older builds.
    // TEST:store::tests[the_last_rex_host_going_away_returns_the_file_to_format_2]
    #[test]
    fn the_last_rex_host_going_away_returns_the_file_to_format_2() {
        let dir = Scratch::new("rex-last");
        std::fs::write(dir.0.join(FILE), FORMAT_2).unwrap();
        let mut store = Store::load(Some(&dir.0), 1000).store;
        store.add_rex_host(rex_host("a1"));
        store.flush().unwrap();
        assert!(!store.remove_rex_host("nobody"));
        assert!(store.remove_rex_host("a1"));
        assert!(store.is_dirty());
        store.flush().unwrap();
        let text = read(&dir, FILE);
        assert!(
            text.trim_start().starts_with("{\n  \"version\": 2"),
            "{text}"
        );
        assert!(!text.contains("rex_hosts"));
        let again = Store::load(Some(&dir.0), 1000);
        assert!(again.problem.is_none());
        assert_eq!(again.store.data().version, VERSION);
        assert!(again.store.rex_hosts().is_empty());
    }

    /// A server's identity is kept the first time and compared after that.
    // TEST:store::tests[a_server_identity_is_kept_once_and_a_different_one_is_reported]
    #[test]
    fn a_server_identity_is_kept_once_and_a_different_one_is_reported() {
        let mut store = Store::empty(None);
        store.add_rex_host(rex_host("a1"));
        assert_eq!(store.note_rex_host_id("nobody", "h"), None);
        assert_eq!(store.note_rex_host_id("a1", "host-1"), Some(Seen::First));
        assert_eq!(store.rex_hosts()[0].host_id.as_deref(), Some("host-1"));
        assert_eq!(store.note_rex_host_id("a1", "host-1"), Some(Seen::Same));
        // Another server answers at the address: nothing is overwritten.
        assert_eq!(store.note_rex_host_id("a1", "host-2"), Some(Seen::Other));
        assert_eq!(store.rex_hosts()[0].host_id.as_deref(), Some("host-1"));
    }

    /// A dogr-backend core record for the tests.
    ///
    /// # Parameters
    /// - `id`: the record's id.
    fn dgrn_host(id: &str) -> DgrnHost {
        DgrnHost {
            id: id.to_owned(),
            name: "core".to_owned(),
            session: format!("s-{id}"),
            host_id: None,
            hide_host: false,
        }
    }

    /// Hidden core records persist `hide_host`, reload cleanly, and can be unhidden with an optional new name.
    #[test]
    fn a_hidden_dgrn_host_can_be_shown_again_and_keeps_backward_compat() {
        let dir = Scratch::new("dgrn-hide-host");
        let mut store = Store::load(Some(&dir.0), 1000).store;
        let mut hidden = dgrn_host("h1");
        hidden.hide_host = true;
        store.add_dgrn_host(hidden);
        store.flush().unwrap();

        let mut loaded = Store::load(Some(&dir.0), 1000).store;
        assert!(loaded.dgrn_hosts()[0].hide_host);
        assert!(!loaded.show_dgrn_host("missing", "x"));
        assert!(loaded.show_dgrn_host("h1", "  Visible  "));
        assert!(!loaded.dgrn_hosts()[0].hide_host);
        assert_eq!(loaded.dgrn_hosts()[0].name, "Visible");
        loaded.flush().unwrap();

        let reloaded = Store::load(Some(&dir.0), 1000).store;
        assert!(!reloaded.dgrn_hosts()[0].hide_host);
        assert_eq!(reloaded.dgrn_hosts()[0].name, "Visible");
    }

    /// The id of a core's computer is kept at the first connection and replaced when the core says another one; a record
    /// that is not there changes nothing; and the file is rewritten only when something changed.
    // TEST:store::tests[a_dogr_backend_core_keeps_the_id_of_its_computer_and_adopts_a_new_one]
    #[test]
    fn a_dogr_backend_core_keeps_the_id_of_its_computer_and_adopts_a_new_one() {
        let dir = Scratch::new("dgrn-host-id");
        let mut store = Store::load(Some(&dir.0), 1000).store;
        store.add_dgrn_host(dgrn_host("d1"));
        assert!(!store.note_dgrn_host_id("nobody", "h"));
        assert!(
            store.note_dgrn_host_id("d1", "h-1"),
            "the first one is kept"
        );
        assert!(
            !store.note_dgrn_host_id("d1", "h-1"),
            "the same one is no change"
        );
        store.flush().unwrap();
        let again = Store::load(Some(&dir.0), 1000).store;
        assert_eq!(again.dgrn_hosts()[0].host_id.as_deref(), Some("h-1"));
        let mut store = again;
        assert!(
            store.note_dgrn_host_id("d1", "h-2"),
            "a new core data gets its id adopted"
        );
        assert_eq!(store.dgrn_hosts()[0].host_id.as_deref(), Some("h-2"));
    }

    /// A person who has no dogr-backend core keeps format 2 or 3; the first core makes format 4 (Rex servers stay in it)
    /// and keeps the file from before, once, under the name of its own format.
    // TEST:store::tests[the_first_dgrn_host_makes_format_4_and_keeps_the_older_file_once]
    #[test]
    fn the_first_dgrn_host_makes_format_4_and_keeps_the_older_file_once() {
        // From format 3: the Rex server is kept, and the format 3 file is copied.
        let dir = Scratch::new("dgrn-from-3");
        std::fs::write(dir.0.join(FILE), FORMAT_2).unwrap();
        let mut store = Store::load(Some(&dir.0), 1000).store;
        store.add_rex_host(rex_host("a1"));
        store.flush().unwrap();
        let format_3 = read(&dir, FILE);
        assert!(format_3.contains("\"version\": 3"));
        assert!(!dir.0.join(V3_COPY).exists());

        assert!(store.add_dgrn_host(dgrn_host("d1")));
        assert!(!store.add_dgrn_host(dgrn_host("d1")), "the same id twice");
        store.flush().unwrap();
        assert_eq!(read(&dir, V3_COPY), format_3);
        assert_eq!(read(&dir, V2_COPY), FORMAT_2, "the first copy stays");
        assert!(read(&dir, FILE).contains("\"version\": 4"));
        let again = Store::load(Some(&dir.0), 1000);
        assert!(again.problem.is_none());
        assert_eq!(again.store.data().version, DGRN_VERSION);
        assert_eq!(again.store.dgrn_hosts(), [dgrn_host("d1")]);
        assert_eq!(again.store.rex_hosts(), [rex_host("a1")]);

        // The copy is made only when the file that is replaced is format 3: take it away and write again.
        std::fs::remove_file(dir.0.join(V3_COPY)).unwrap();
        let mut store = again.store;
        assert!(store.add_dgrn_host(dgrn_host("d2")));
        store.flush().unwrap();
        assert!(!dir.0.join(V3_COPY).exists());

        // From format 2 straight to 4 (no Rex server): the format 2 file is the one that is kept.
        let dir = Scratch::new("dgrn-from-2");
        std::fs::write(dir.0.join(FILE), FORMAT_2).unwrap();
        let mut store = Store::load(Some(&dir.0), 1000).store;
        store.add_dgrn_host(dgrn_host("d1"));
        store.flush().unwrap();
        assert_eq!(read(&dir, V2_COPY), FORMAT_2);
        assert!(!dir.0.join(V3_COPY).exists());
        assert!(read(&dir, FILE).contains("\"version\": 4"));
    }

    /// Removing the last dogr-backend core gives the file back to older builds: format 3 while Rex servers are kept,
    /// format 2 when nothing else needs a newer one.
    // TEST:store::tests[the_last_dgrn_host_going_away_returns_the_file_to_the_format_it_needs]
    #[test]
    fn the_last_dgrn_host_going_away_returns_the_file_to_the_format_it_needs() {
        let dir = Scratch::new("dgrn-last");
        std::fs::write(dir.0.join(FILE), FORMAT_2).unwrap();
        let mut store = Store::load(Some(&dir.0), 1000).store;
        store.add_rex_host(rex_host("a1"));
        store.add_dgrn_host(dgrn_host("d1"));
        store.flush().unwrap();
        assert!(!store.remove_dgrn_host("nobody"));
        assert!(store.remove_dgrn_host("d1"));
        assert!(store.is_dirty());
        store.flush().unwrap();
        let text = read(&dir, FILE);
        assert!(text.contains("\"version\": 3"), "{text}");
        assert!(!text.contains("dgrn_hosts"));
        assert!(store.remove_rex_host("a1"));
        store.flush().unwrap();
        let text = read(&dir, FILE);
        assert!(text.contains("\"version\": 2"), "{text}");
        let again = Store::load(Some(&dir.0), 1000);
        assert!(again.problem.is_none());
        assert_eq!(again.store.data().version, VERSION);
        assert!(again.store.dgrn_hosts().is_empty());
    }

    /// A file of a format newer than this build knows is set aside, and formats 3, 4 and 5 are not mistaken for one.
    // TEST:store::tests[a_format_6_file_is_set_aside_and_formats_3_to_5_are_read]
    #[test]
    fn a_format_6_file_is_set_aside_and_formats_3_to_5_are_read() {
        let dir = Scratch::new("format6");
        std::fs::write(dir.0.join(FILE), r#"{"version": 6, "machines": {}}"#).unwrap();
        assert!(Store::load(Some(&dir.0), 1000).problem.is_some());
        assert!(dir.0.join(format!("{FILE}.broken")).exists());
        for version in [3, 4, 5] {
            std::fs::write(
                dir.0.join(FILE),
                format!(r#"{{"version": {version}, "machines": {{}}}}"#),
            )
            .unwrap();
            assert!(Store::load(Some(&dir.0), 1000).problem.is_none());
        }
    }

    /// A file from before herdr-core sessions were records gets one record for its session, once, and becomes format 5;
    /// the format 4 file it was is kept beside it, once.
    // TEST:store::tests[an_old_file_gets_one_record_for_its_session_once]
    #[test]
    fn an_old_file_gets_one_record_for_its_session_once() {
        let dir = Scratch::new("cores-listed");
        std::fs::write(
            dir.0.join(FILE),
            r#"{"version": 4, "machines": {}, "dgrn_hosts": [{"id": "d1", "name": "", "session": "default"}]}"#,
        )
        .unwrap();
        let mut store = Store::load(Some(&dir.0), 1000).store;
        assert!(!store.cores_listed());
        // A run tied to a core by the environment adds nothing and leaves the list open.
        assert!(!store.list_cores(None));
        assert!(!store.cores_listed());
        assert!(store.list_cores(Some("work")));
        assert!(!store.list_cores(Some("other")), "only once");
        let ids: Vec<&str> = store.dgrn_hosts().iter().map(|h| h.id.as_str()).collect();
        assert_eq!(ids, [crate::dgrn_hosts::LEGACY_ID, "d1"]);
        store.flush().unwrap();
        assert!(read(&dir, FILE).contains("\"version\": 5"));
        assert!(read(&dir, V4_COPY).contains("\"version\": 4"));
        // Removing every record does not open the list again, so the old session is not brought back.
        assert!(store.remove_dgrn_host(crate::dgrn_hosts::LEGACY_ID));
        assert!(store.remove_dgrn_host("d1"));
        store.flush().unwrap();
        let again = Store::load(Some(&dir.0), 1000).store;
        assert!(again.cores_listed());
        assert!(again.dgrn_hosts().is_empty());
        assert_eq!(again.data().version, CORES_VERSION);
    }

    /// A folder with no file starts with a whole list (a new person has no old core), and writes nothing until something
    /// changes.
    // TEST:store::tests[a_new_file_starts_with_a_whole_list_of_cores]
    #[test]
    fn a_new_file_starts_with_a_whole_list_of_cores() {
        let dir = Scratch::new("cores-new");
        let mut store = Store::load(Some(&dir.0), 1000).store;
        assert!(store.cores_listed());
        assert!(!store.list_cores(Some("default")));
        assert!(store.dgrn_hosts().is_empty());
        store.flush().unwrap();
        assert!(!dir.0.join(FILE).exists());
    }

    /// When the copy of the format 2 file cannot be written, the file is not replaced; the flush says so and tries the
    /// copy again, and format 3 is written only after the copy exists.
    // TEST:store::tests[a_failed_format_2_copy_holds_back_the_format_3_file]
    #[cfg(unix)]
    #[test]
    fn a_failed_format_2_copy_holds_back_the_format_3_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = Scratch::new("rex-held");
        std::fs::write(dir.0.join(FILE), FORMAT_2).unwrap();
        let mut store = Store::load(Some(&dir.0), 1000).store;
        store.add_rex_host(rex_host("a1"));
        // A folder nobody can add files to makes the copy fail (the replacement of the file would fail too, so the test
        // checks the error, not only the bytes).
        std::fs::set_permissions(&dir.0, std::fs::Permissions::from_mode(0o555)).unwrap();
        let held = store.flush();
        let kept = read(&dir, FILE);
        let copy_made = dir.0.join(V2_COPY).exists();
        std::fs::set_permissions(&dir.0, std::fs::Permissions::from_mode(0o755)).unwrap();
        if copy_made {
            // The account can write into a read-only folder (root): the case cannot be made here.
            return;
        }
        assert!(
            held.is_err(),
            "the flush must not pass over the missing copy"
        );
        assert_eq!(kept, FORMAT_2, "the file must stay as it was");
        assert!(store.is_dirty(), "the change is still to be written");
        store.flush().unwrap();
        assert_eq!(read(&dir, V2_COPY), FORMAT_2);
        assert!(read(&dir, FILE).contains("\"version\": 3"));
        assert!(!store.is_dirty());
    }

    #[test]
    fn an_alias_is_trimmed_cut_and_cleared() {
        let mut store = Store::empty(None);
        store.set_machine_alias("", "  Office Mac  ");
        assert_eq!(store.machine_alias(""), Some("Office Mac"));
        store.set_machine_alias("", &"x".repeat(ALIAS_LIMIT + 50));
        assert_eq!(
            store.machine_alias("").map(|a| a.chars().count()),
            Some(ALIAS_LIMIT)
        );
        store.set_machine_alias("", "   ");
        assert_eq!(store.machine_alias(""), None);
    }

    #[test]
    fn aliases_are_kept_per_entry() {
        let mut store = Store::empty(None);
        store.set_space_alias("box", "w1", "API", 1000);
        store.set_space_alias("box", "w2", "Web", 1000);
        store.set_pane_alias("t1", "local", 1000);
        store.set_pane_alias("box/t1", "remote", 1000);
        assert_eq!(store.space_alias("box", "w1"), Some("API"));
        assert_eq!(
            store.space_alias("", "w1"),
            None,
            "another machine has its own spaces"
        );
        assert_eq!(store.pane_alias("t1"), Some("local"));
        assert_eq!(store.pane_alias("box/t1"), Some("remote"));
        // An empty alias removes the pane entry altogether.
        store.set_pane_alias("t1", "", 1000);
        assert!(!store.data().panes.contains_key("t1"));
    }

    /// A space keeps the name it was first seen with while the core's name moves (the first pane closed, its program
    /// went to another folder); a name from a layout document and a person's own name still win.
    // TEST:store::tests[a_space_keeps_the_name_it_was_first_seen_with]
    /// The core's id of the implicit space.
    const IMPLICIT: &str = "herdr-core";

    #[test]
    fn a_space_keeps_the_name_it_was_first_seen_with() {
        let mut store = Store::empty(None);
        let mut world = machine(None, &[("sp1", "app"), ("sp2", "sp2"), ("sp3", "docs")]);
        assert!(store.sync(&world, 1000));
        // `sp2` has no real name yet (its label is its id): nothing is kept for it.
        assert_eq!(store.space_origin(&this(), "sp1"), Some("app"));
        assert_eq!(store.space_origin(&this(), "sp2"), None);
        // The core's name changes (the first pane went): the card keeps the first name; the unnamed `sp2` follows the core
        // until it has a real name, which it then keeps.
        world.workspaces[0].label = "other".to_owned();
        world.workspaces[1].label = "tools".to_owned();
        assert!(store.sync(&world, 1001));
        assert_eq!(store.space_title(&this(), &world.workspaces[0]), "app");
        assert_eq!(store.original_name(&this(), &world.workspaces[0]), "app");
        assert_eq!(store.space_title(&this(), &world.workspaces[1]), "tools");
        world.workspaces[1].label = "elsewhere".to_owned();
        store.sync(&world, 1002);
        assert_eq!(store.space_title(&this(), &world.workspaces[1]), "tools");
        // A person's name beats it, and clearing that name goes back to the first name, not to the core's present one.
        store.set_space_alias(&this(), "sp1", "API", 1003);
        assert_eq!(store.space_title(&this(), &world.workspaces[0]), "API");
        assert_eq!(store.original_name(&this(), &world.workspaces[0]), "app");
        store.set_space_alias(&this(), "sp1", "", 1004);
        assert_eq!(store.space_title(&this(), &world.workspaces[0]), "app");
        // A name from a layout document is a person's choice made elsewhere: it is followed, and nothing is kept for it.
        world.workspaces[2].name = Some("renamed".to_owned());
        world.workspaces[2].label = "renamed".to_owned();
        assert_eq!(store.space_title(&this(), &world.workspaces[2]), "renamed");
        let mut fresh = Store::empty(None);
        fresh.sync(&world, 1000);
        assert_eq!(fresh.space_origin(&this(), "sp3"), None);
        // The implicit space is never kept, and the same world again changes nothing.
        let mut loose = machine(None, &[(IMPLICIT, "loose")]);
        loose.workspaces[0].implicit = true;
        fresh.sync(&loose, 1000);
        assert_eq!(fresh.space_origin(&this(), IMPLICIT), None);
        assert!(!store.sync(&world, 1003));
    }

    #[test]
    fn the_first_six_spaces_take_the_six_colours_in_order() {
        let mut store = Store::empty(None);
        let ids = ["a", "b", "c", "d", "e", "f", "g"];
        let spaces: Vec<(&str, &str)> = ids.iter().map(|i| (*i, *i)).collect();
        assert!(store.sync(&machine(None, &spaces), 1000));
        // The seventh starts over with the first colour (all six are used once).
        assert_eq!(colours(&store, &ids), [0, 1, 2, 3, 4, 5, 0]);
    }

    #[test]
    fn a_colour_stays_when_the_list_changes_around_it() {
        let mut store = Store::empty(None);
        store.sync(&machine(None, &[("a", "a"), ("b", "b")]), 1000);
        // The same list again changes nothing.
        assert!(!store.sync(&machine(None, &[("a", "a"), ("b", "b")]), 1001));
        store.sync(&machine(None, &[("b", "b"), ("c", "c"), ("a", "a")]), 1002);
        assert_eq!(colours(&store, &["a", "b", "c"]), [0, 1, 2]);
    }

    #[test]
    fn a_vanished_space_frees_its_colour() {
        let mut store = Store::empty(None);
        store.sync(&machine(None, &[("a", "a"), ("b", "b"), ("c", "c")]), 1000);
        // `a` (colour 0) is gone, so the next new space takes colour 0 again.
        store.sync(&machine(None, &[("b", "b"), ("c", "c"), ("d", "d")]), 1001);
        assert_eq!(store.colour_slot(&this(), "d"), 0);
        assert_eq!(store.data().machines[&this()].spaces["a"].colour, None);
    }

    #[test]
    fn an_empty_list_changes_nothing() {
        // A failed read lists no spaces; forgetting every colour then would reshuffle them on the next good read.
        let mut store = Store::empty(None);
        store.sync(&machine(None, &[("a", "a"), ("b", "b")]), 1000);
        assert!(!store.sync(&machine(None, &[]), 1001));
        assert_eq!(store.colour_slot(&this(), "b"), 1);
    }

    #[test]
    fn the_home_space_takes_no_colour() {
        let mut store = Store::empty(None);
        store.sync(&machine(None, &[("home", "~"), ("a", "a")]), 1000);
        assert_eq!(store.data().machines[&this()].spaces["home"].colour, None);
        // It still draws with the first colour, and it does not use one up.
        assert_eq!(store.colour_slot(&this(), "home"), 0);
        assert_eq!(store.colour_slot(&this(), "a"), 0);
    }

    #[test]
    fn a_refresh_writes_seen_only_when_it_is_old() {
        let mut store = Store::empty(None);
        store.sync(&machine(None, &[("a", "a")]), 1000);
        store.set_pane_alias(&t::pane_key("this", "t0"), "x", 1000);
        store.flush().unwrap();
        // Ten minutes later: nothing to write.
        assert!(!store.sync(&machine(None, &[("a", "a")]), 1600));
        assert!(!store.is_dirty());
        // Two hours later the entries count as seen again, once.
        assert!(store.sync(&machine(None, &[("a", "a")]), 1000 + 7200));
        assert_eq!(store.data().machines[&this()].spaces["a"].seen, 8200);
        assert_eq!(store.data().panes[&t::pane_key("this", "t0")].seen, 8200);
        assert!(store.is_dirty());
    }

    #[test]
    fn a_splits_key_names_the_space_and_the_tab() {
        assert_eq!(splits_key("sp1", "tb2"), "sp1/tb2");
        // Two spaces may both have a tab "1": their layouts must not meet.
        assert_ne!(splits_key("sp1", "1"), splits_key("sp2", "1"));
    }

    #[test]
    fn a_saved_order_keeps_what_is_present_and_adds_what_is_new() {
        let ids = |l: &[&str]| l.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        // `x` is gone, `c` is new: the person's order stays and `c` goes to the end.
        assert_eq!(
            ordered(&ids(&["a", "b", "c"]), &ids(&["b", "x", "a"])),
            ids(&["b", "a", "c"])
        );
        assert_eq!(ordered(&ids(&["a", "b"]), &[]), ids(&["a", "b"]));
        assert_eq!(ordered(&[], &ids(&["a"])), Vec::<String>::new());
        // A repeated id is shown once.
        assert_eq!(ordered(&ids(&["a"]), &ids(&["a", "a"])), ids(&["a"]));
        let mut store = Store::empty(None);
        store.set_space_order("", ids(&["b", "a"]));
        assert_eq!(
            store.space_order("", &ids(&["a", "b", "c"])),
            ids(&["b", "a", "c"])
        );
    }

    #[test]
    fn old_entries_are_deleted_when_the_file_is_read() {
        let dir = Scratch::new("old");
        let mut store = Store::empty(Some(dir.0.clone()));
        store.set_space_alias("box", "old", "Old", 1000);
        store.set_space_alias("box", "new", "New", LATE - 10);
        store.set_space_order("box", vec!["old".into(), "new".into()]);
        store.set_pane_alias("box/t1", "old pane", 1000);
        store.set_pane_alias("box/t2", "new pane", LATE - 10);
        store.set_splits(
            "box",
            "tab-old",
            Some(SplitNode::Leaf { pane: "t1".into() }),
            1000,
        );
        store.flush().unwrap();
        let loaded = Store::load(Some(&dir.0), LATE);
        let store = loaded.store;
        assert_eq!(store.space_alias("box", "old"), None);
        assert_eq!(store.space_alias("box", "new"), Some("New"));
        assert_eq!(store.pane_alias("box/t1"), None);
        assert_eq!(store.pane_alias("box/t2"), Some("new pane"));
        assert!(store.splits("box", "tab-old").is_none());
        // The deleted space is also gone from the order list.
        assert_eq!(
            store.data().machines["box"].space_order,
            vec!["new".to_owned()]
        );
        assert!(
            store.is_dirty(),
            "the clean-up is written at the next flush"
        );
    }

    #[test]
    fn a_machine_left_with_nothing_is_deleted() {
        let mut store = Store::empty(None);
        store.set_space_alias("box", "w", "X", 1000);
        assert!(store.gc(LATE));
        assert!(store.data().machines.is_empty());
        // A machine with an alias stays however old: the alias has no `seen`.
        store.set_machine_alias("box", "Build box");
        assert!(!store.gc(LATE * 2));
        assert_eq!(store.machine_alias("box"), Some("Build box"));
    }

    #[test]
    fn forgetting_a_machine_drops_its_panes_too() {
        let mut store = Store::empty(None);
        let (boxed, boxer, home) = (
            t::machine_key("box"),
            t::machine_key("boxer"),
            t::machine_key("this"),
        );
        store.set_machine_alias(&boxed, "B");
        store.set_pane_alias(&t::pane_key("box", "box/t1"), "x", 1000);
        store.set_pane_alias(&t::pane_key("boxer", "boxer/t1"), "other machine", 1000);
        store.set_pane_alias(&t::pane_key("this", "t1"), "local", 1000);
        store.forget_machine(&boxed);
        assert_eq!(store.machine_alias(&boxed), None);
        assert_eq!(store.pane_alias(&t::pane_key("box", "box/t1")), None);
        // A machine whose key only starts like the forgotten one keeps its panes.
        assert_eq!(
            store.pane_alias(&t::pane_key("boxer", "boxer/t1")),
            Some("other machine")
        );
        assert_eq!(store.pane_alias(&t::pane_key("this", "t1")), Some("local"));
        // An empty key names no machine.
        store.set_machine_alias("", "Mine");
        store.forget_machine("");
        assert_eq!(store.machine_alias(""), Some("Mine"));
        assert!(!home.is_empty() && !boxer.is_empty());
    }

    #[test]
    fn a_machine_picture_is_kept_only_when_listed() {
        let mut store = Store::empty(None);
        store.set_emoji("box", Some("🦊"));
        assert_eq!(store.emoji("box"), Some("🦊"));
        // A picture that is not on the list takes the picture away (the automatic badge comes back).
        store.set_emoji("box", Some("🐶"));
        assert_eq!(store.emoji("box"), None);
        store.set_emoji("box", Some("🍎"));
        store.set_emoji("box", None);
        assert_eq!(store.emoji("box"), None);
        assert_eq!(store.emoji("never"), None);
    }

    #[test]
    fn a_group_needs_a_name_and_a_machine() {
        let mut store = Store::empty(None);
        assert_eq!(store.add_group("  ", &["box".to_owned()]), None);
        assert_eq!(store.add_group("Work", &[]), None);
        assert!(store.groups().is_empty());
        // Repeated machines are kept once, in the order given.
        let id = store
            .add_group(" Work ", &["b".to_owned(), "a".to_owned(), "b".to_owned()])
            .unwrap();
        let group = store.group(&id).unwrap();
        assert_eq!(group.name, "Work");
        assert_eq!(group.machines, ["b", "a"]);
        // An edit that would leave the group with no name or no machine is refused and changes nothing.
        assert!(!store.edit_group(&id, "", &["a".to_owned()]));
        assert!(!store.edit_group(&id, "Work", &[]));
        assert_eq!(store.group(&id).unwrap().machines, ["b", "a"]);
    }

    #[test]
    fn groups_are_added_edited_and_removed() {
        let dir = Scratch::new("groups");
        let mut store = Store::empty(Some(dir.0.clone()));
        let first = store
            .add_group("One", &["".to_owned(), "box".to_owned()])
            .unwrap();
        let second = store.add_group("Two", &["box".to_owned()]).unwrap();
        assert_ne!(first, second);
        // A card order of the first group is dropped for a machine that leaves it.
        store.change_listing(&first, |l| {
            l.order = vec![
                crate::groups::SpaceKey::new("", "a"),
                crate::groups::SpaceKey::new("box", "b"),
            ];
            true
        });
        assert!(store.edit_group(&first, "Mine", &["".to_owned()]));
        assert_eq!(store.group(&first).unwrap().name, "Mine");
        assert_eq!(
            store.listing(&first).order,
            vec![crate::groups::SpaceKey::new("", "a")]
        );
        // The file keeps them.
        store.flush().unwrap();
        let again = Store::load(Some(&dir.0), 1000).store;
        assert_eq!(again.groups().len(), 2);
        // A removed group is gone, and a new group never takes the id of one that exists.
        assert!(store.remove_group(&first));
        assert!(!store.remove_group(&first));
        let third = store.add_group("Three", &["".to_owned()]).unwrap();
        assert_ne!(third, second);
        assert_eq!(store.groups().len(), 2);
    }

    #[test]
    fn the_built_in_group_comes_first_and_a_group_shows_only_present_machines() {
        let mut store = Store::empty(None);
        assert!(store.visible_groups(&[]).is_empty());
        let id = store
            .add_group(
                "Pair",
                &["".to_owned(), "gone".to_owned(), "box".to_owned()],
            )
            .unwrap();
        store.add_group("Away", &["gone".to_owned()]).unwrap();
        let present = vec!["".to_owned(), "box".to_owned()];
        let shown = store.visible_groups(&present);
        // The built-in group (all machines), then the group with its present machines; the group with none present is left out.
        assert_eq!(
            shown.iter().map(|g| g.id.as_str()).collect::<Vec<_>>(),
            [crate::groups::ALL_ID, id.as_str()]
        );
        assert_eq!(shown[0].machines, present);
        assert_eq!(shown[1].machines, ["", "box"]);
        // The file still keeps the absent machine: the world may be empty for a moment.
        assert_eq!(store.group(&id).unwrap().machines, ["", "gone", "box"]);
        // With only this computer the built-in group is there too.
        assert_eq!(
            store.visible_groups(&["".to_owned()])[0].id,
            crate::groups::ALL_ID
        );
    }

    #[test]
    fn a_groups_listing_is_kept_apart_from_the_machines_and_the_built_in_one_has_its_own() {
        let dir = Scratch::new("listing");
        let mut store = Store::empty(Some(dir.0.clone()));
        let id = store
            .add_group("G", &["".to_owned(), "box".to_owned()])
            .unwrap();
        assert!(store.change_listing(&id, |l| {
            l.mode = Mode::Urgency;
            true
        }));
        assert!(store.change_listing(crate::groups::ALL_ID, |l| {
            l.fold = true;
            true
        }));
        // A change that says "nothing changed" does not dirty the file; an unknown group is not changed.
        store.flush().unwrap();
        assert!(!store.change_listing(&id, |_| false));
        assert!(!store.is_dirty());
        assert!(!store.change_listing("nope", |_| true));
        // The machine's own settings did not move.
        assert_eq!(store.mode(""), Mode::Tree);
        assert!(!store.fold(""));
        let again = Store::load(Some(&dir.0), 1000).store;
        assert_eq!(again.listing(&id).mode, Mode::Urgency);
        assert!(again.listing(crate::groups::ALL_ID).fold);
        assert_eq!(
            again.listing("nope"),
            crate::groups::GroupListing::default()
        );
    }

    #[test]
    fn forgetting_a_machine_takes_it_out_of_the_groups() {
        let mut store = Store::empty(None);
        let pair = store
            .add_group("Pair", &["".to_owned(), "box".to_owned()])
            .unwrap();
        let only = store.add_group("Only box", &["box".to_owned()]).unwrap();
        store.change_listing(crate::groups::ALL_ID, |l| {
            l.order = vec![crate::groups::SpaceKey::new("box", "c")];
            true
        });
        store.forget_machine("box");
        // The group that had other machines stays with them; the group left with none is deleted; the places are forgotten.
        assert_eq!(store.group(&pair).unwrap().machines, [""]);
        assert!(store.group(&only).is_none());
        assert!(store.listing(crate::groups::ALL_ID).order.is_empty());
        assert!(store.is_dirty());
    }
}
