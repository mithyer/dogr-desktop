//! The clipboard panel's items as plain data: what one item holds, how its attachments are named and written into its
//! text, the order of the list, the limits and the age shown on a row (see `docs/design.md`, "Clipboard").
//!
//! An item is kept on one machine, in `~/.dogr/clipboard/<id>/`: `text.txt` is the text (what "Copy" copies),
//! `item.json` the [`Meta`] (title, pin, times, attachments) and `files/` the attachments. The text names each attachment
//! by its full path on that machine, written as the shell there reads it; the editor shows each such path as one token
//! that is deleted whole. The text is the only truth: the tokens are found again in it after every change ([`scan`]),
//! and an attachment whose path is no longer in the text goes away at the next save.
// TEST:clipboard::tests (this file)
use serde::{Deserialize, Serialize};
use std::ops::Range;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// The most items one machine keeps; a save that goes over drops the oldest unpinned ones (pinned items are never
/// dropped), as the iOS app does.
pub const MAX_ITEMS: usize = 50;

/// The most attachments one item holds.
pub const MAX_FILES: usize = 8;

/// The biggest attachment kept on this computer, in bytes (the iOS app's limit).
pub const LOCAL_FILE_LIMIT: u64 = 25_000_000;

/// The biggest attachment sent to another machine, in bytes (under the backend's limit for one call).
pub const REMOTE_FILE_LIMIT: u64 = dogr_hc::clipboard::REMOTE_FILE_LIMIT as u64;

/// How long a deleted item can be brought back, in milliseconds.
pub const UNDO_MS: u64 = 6_000;

/// The longest file name given to an attachment, in characters (the extension included).
const NAME_LIMIT: usize = 80;

/// The version written into a new `item.json`.
const META_VERSION: u32 = 1;

/// How the shell of an item's machine reads a path: a Unix shell (`sh`, also used for every other machine) or the
/// Windows command line (this computer when it runs Windows).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathStyle {
    /// `/home/x/.dogr/clipboard/...`, quoted with `'...'`.
    Unix,
    /// `C:\Users\x\.dogr\clipboard\...`, quoted with `"..."`.
    Windows,
}

/// One attachment as `item.json` records it.
// TEST:clipboard::tests[the_details_are_read_and_written]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileMeta {
    /// The file's name in the item's `files/` folder ([`file_name`] made it).
    pub name: String,
    /// The name the file had where it came from (shown on its chip when it differs).
    #[serde(default)]
    pub original: String,
    /// Its size in bytes.
    #[serde(default)]
    pub size: u64,
}

/// What `item.json` holds.
// TEST:clipboard::tests[the_details_are_read_and_written]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Meta {
    /// The format's version.
    #[serde(default = "meta_version")]
    pub version: u32,
    /// The name the person gave the item; may be empty (the list then shows the first line of the text).
    #[serde(default)]
    pub title: String,
    /// Pinned items come first and are never dropped.
    #[serde(default)]
    pub pinned: bool,
    /// When the item was made, in milliseconds since 1970 (UTC).
    #[serde(default)]
    pub created: u64,
    /// When it was last saved, in milliseconds since 1970 (UTC). A save checks that it did not change since the editor
    /// read it (another window saved the item in between).
    #[serde(default)]
    pub updated: u64,
    /// The attachments, in the order they were added.
    #[serde(default)]
    pub files: Vec<FileMeta>,
}

impl Default for Meta {
    fn default() -> Meta {
        Meta {
            version: META_VERSION,
            title: String::new(),
            pinned: false,
            created: 0,
            updated: 0,
            files: Vec::new(),
        }
    }
}

/// The version of a `item.json` that names none.
fn meta_version() -> u32 {
    META_VERSION
}

/// One item of a machine's clipboard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// Its id: eight lowercase hex digits, the name of its folder.
    pub id: String,
    /// Its details.
    pub meta: Meta,
    /// Its text.
    pub text: String,
}

impl Item {
    /// Reads an item from the bytes of its two files. A damaged `item.json` gives an item with empty details, so that the
    /// text is still shown (and a save writes good details again).
    ///
    /// # Parameters
    /// - `id`: the item's id.
    /// - `meta`: the bytes of `item.json`.
    /// - `text`: the bytes of `text.txt` (a byte that is not UTF-8 becomes a replacement character).
    ///
    /// # Returns
    /// The item.
    // TEST:clipboard::tests[the_details_are_read_and_written]
    pub fn read(id: &str, meta: &[u8], text: &[u8]) -> Item {
        Item {
            id: id.to_owned(),
            meta: serde_json::from_slice(meta).unwrap_or_default(),
            text: String::from_utf8_lossy(text).into_owned(),
        }
    }

    /// The bytes of the item's `item.json`.
    ///
    /// # Returns
    /// Pretty JSON, so a person can read the file.
    // TEST:clipboard::tests[the_details_are_read_and_written]
    pub fn meta_bytes(&self) -> Vec<u8> {
        serde_json::to_vec_pretty(&self.meta).unwrap_or_default()
    }

    /// The text as a row of the list shows it: the path of each attachment ([`path_text`]) is replaced by the file's
    /// name, so the long folder of the clipboard does not push the person's words out of the row.
    ///
    /// # Parameters
    /// - `root`: the clipboard's folder on the item's machine.
    /// - `style`: how that machine's shell reads a path.
    ///
    /// # Returns
    /// The text with the paths shortened; the text as it is when it names no attachment.
    // TEST:clipboard::tests[a_row_shows_the_title_or_the_first_line]
    pub fn shown_text(&self, root: &str, style: PathStyle) -> String {
        let paths: Vec<(String, String)> = self
            .meta
            .files
            .iter()
            .map(|file| {
                (
                    file.name.clone(),
                    path_text(root, &self.id, &file.name, style),
                )
            })
            .collect();
        let found = scan(&self.text, &paths);
        rewrite(&self.text, &found, &|name| name.to_owned())
    }

    /// The line a row of the list shows first: the title, or the first line of the text that is not blank (with the
    /// attachments' paths shortened to their names, [`Item::shown_text`]).
    ///
    /// # Parameters
    /// - `root`: the clipboard's folder on the item's machine.
    /// - `style`: how that machine's shell reads a path.
    ///
    /// # Returns
    /// The line, trimmed; empty when the item holds neither.
    // TEST:clipboard::tests[a_row_shows_the_title_or_the_first_line]
    pub fn headline(&self, root: &str, style: PathStyle) -> String {
        let title = self.meta.title.trim();
        if !title.is_empty() {
            return title.to_owned();
        }
        self.shown_text(root, style)
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("")
            .to_owned()
    }

    /// The text under the headline: the whole text when the headline is the title, else the text after its first line
    /// (with the attachments' paths shortened to their names, [`Item::shown_text`]).
    ///
    /// # Parameters
    /// - `root`: the clipboard's folder on the item's machine.
    /// - `style`: how that machine's shell reads a path.
    ///
    /// # Returns
    /// The text, trimmed (the row cuts it to what fits).
    // TEST:clipboard::tests[a_row_shows_the_title_or_the_first_line]
    pub fn excerpt(&self, root: &str, style: PathStyle) -> String {
        let shown = self.shown_text(root, style);
        let body = shown.trim();
        if !self.meta.title.trim().is_empty() {
            return body.to_owned();
        }
        match body.find('\n') {
            Some(at) => body[at..].trim().to_owned(),
            None => String::new(),
        }
    }

    /// Whether the title or the text holds the words typed into the search field (letter case does not count).
    ///
    /// # Parameters
    /// - `query`: what was typed; blank matches every item.
    ///
    /// # Returns
    /// `true` when the item matches.
    // TEST:clipboard::tests[search_looks_at_the_title_and_the_text]
    pub fn matches(&self, query: &str) -> bool {
        let words = query.trim().to_lowercase();
        words.is_empty()
            || self.meta.title.to_lowercase().contains(&words)
            || self.text.to_lowercase().contains(&words)
    }
}

/// Puts items in the order of the list: pinned first, then the most recently saved.
///
/// # Parameters
/// - `items`: the items; sorted in place.
// TEST:clipboard::tests[pinned_items_come_first_and_the_oldest_unpinned_go]
pub fn order(items: &mut [Item]) {
    items.sort_by(|a, b| {
        b.meta
            .pinned
            .cmp(&a.meta.pinned)
            .then(b.meta.updated.cmp(&a.meta.updated))
            .then(a.id.cmp(&b.id))
    });
}

/// The items to drop so that at most [`MAX_ITEMS`] are left: the oldest unpinned ones, never the one just saved.
///
/// # Parameters
/// - `items`: every item of the machine.
/// - `keep`: the id of the item just saved.
///
/// # Returns
/// The ids to remove, oldest first.
// TEST:clipboard::tests[pinned_items_come_first_and_the_oldest_unpinned_go]
pub fn prune(items: &[Item], keep: &str) -> Vec<String> {
    let extra = items.len().saturating_sub(MAX_ITEMS);
    let mut candidates: Vec<&Item> = items
        .iter()
        .filter(|item| !item.meta.pinned && item.id != keep)
        .collect();
    candidates.sort_by_key(|item| (item.meta.updated, item.id.clone()));
    candidates
        .into_iter()
        .take(extra)
        .map(|item| item.id.clone())
        .collect()
}

/// A new item id that no item has yet.
///
/// # Parameters
/// - `seed`: a number that differs from call to call (the clock's nanoseconds).
/// - `taken`: the ids in use.
///
/// # Returns
/// Eight lowercase hex digits.
// TEST:clipboard::tests[a_new_id_is_free]
pub fn new_id(seed: u64, taken: &[&str]) -> String {
    let mut value = seed ^ (seed >> 29) ^ 0x9e37_79b9_7f4a_7c15;
    loop {
        // A mix of the bits, so ids made close together do not look alike.
        value = value.wrapping_mul(0xbf58_476d_1ce4_e5b9).rotate_left(31);
        let id = format!("{:08x}", (value >> 32) as u32);
        if !taken.contains(&id.as_str()) {
            return id;
        }
    }
}

/// The clock now, in milliseconds since 1970 (UTC).
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// The `updated` time of a save: the clock, but always later than the time before (two saves in one millisecond, or
/// a clock that went back, must still differ, as the save check compares them).
///
/// # Parameters
/// - `previous`: the item's `updated` before this save.
/// - `now`: the clock.
// TEST:clipboard::tests[a_save_is_always_later]
pub fn next_updated(previous: u64, now: u64) -> u64 {
    now.max(previous.saturating_add(1))
}

/// The name an attachment gets in the item's folder: the original name with every character that a shell would read
/// as something else (a space, a quote, `$`, `;`, ...) made a `-`, letters of any language kept, cut to
/// [`NAME_LIMIT`] characters with the extension kept.
///
/// # Parameters
/// - `original`: the file's name where it came from.
///
/// # Returns
/// A name the clipboard's scripts accept (never empty, never hidden).
// TEST:clipboard::tests[file_names_are_safe_for_a_shell]
pub fn file_name(original: &str) -> String {
    let mut name = String::new();
    for c in original.chars() {
        let keep = c.is_alphanumeric() || matches!(c, '.' | '_' | '-');
        let c = if keep { c } else { '-' };
        // Runs of `-` become one.
        if !(c == '-' && name.ends_with('-')) {
            name.push(c);
        }
    }
    let name = name.trim_start_matches(['.', '-']).trim_end_matches('-');
    let name = if name.is_empty() { "file" } else { name };
    if name.chars().count() <= NAME_LIMIT {
        return name.to_owned();
    }
    // Too long: keep the extension (when it is short) and cut the stem.
    let (stem, ext) = split_extension(name);
    let ext: String = if ext.chars().count() <= 10 {
        ext.to_owned()
    } else {
        String::new()
    };
    let room = NAME_LIMIT.saturating_sub(ext.chars().count());
    let stem: String = stem.chars().take(room).collect();
    format!("{}{ext}", stem.trim_end_matches(['.', '-']))
}

/// A name that no other attachment of the item has: `name`, else `stem-2.ext`, `stem-3.ext`, ...
///
/// # Parameters
/// - `name`: the wished name (from [`file_name`]).
/// - `taken`: the names in use in the item (saved, added or still on their way).
///
/// # Returns
/// The free name.
// TEST:clipboard::tests[file_names_are_safe_for_a_shell]
pub fn unique_name(name: &str, taken: &[String]) -> String {
    if !taken.iter().any(|t| t == name) {
        return name.to_owned();
    }
    let (stem, ext) = split_extension(name);
    (2..)
        .map(|n| format!("{stem}-{n}{ext}"))
        .find(|candidate| !taken.iter().any(|t| t == candidate))
        .unwrap_or_else(|| name.to_owned())
}

/// Splits a name into its stem and its extension (with the dot; empty when there is none).
///
/// # Parameters
/// - `name`: the name.
fn split_extension(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(at) if at > 0 => name.split_at(at),
        _ => (name, ""),
    }
}

/// What pasting or dropping a local folder into a clipboard item should do.
// TEST:clipboard::tests[folder_paste_behaviour_depends_on_local_or_remote_clipboard]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FolderPaste {
    /// Insert this shell-quoted path directly into the editor text (local clipboard).
    Insert(String),
    /// Refuse the path because it is empty or holds a control character (such as a newline).
    Unsafe,
    /// Refuse the folder because the open clipboard belongs to another machine where folders cannot be uploaded and
    /// local paths do not work.
    RemoteRefused,
}

/// Quotes a path for the shell of `style` when it holds a space or another special character.
///
/// # Parameters
/// - `path`: the path as text.
/// - `style`: how the machine's shell reads a path.
///
/// # Returns
/// The path as the shell reads it.
fn quote_for_shell(path: &str, style: PathStyle) -> String {
    match style {
        PathStyle::Unix => {
            let plain = path
                .chars()
                .all(|c| c.is_alphanumeric() || "/._-+,:@%=".contains(c));
            if plain {
                path.to_owned()
            } else {
                format!("'{}'", path.replace('\'', r"'\''"))
            }
        }
        PathStyle::Windows => {
            let plain = !path
                .chars()
                .any(|c| c.is_whitespace() || "&()[]{}^=;!'+,`~%\"".contains(c));
            if plain {
                path.to_owned()
            } else {
                format!("\"{path}\"")
            }
        }
    }
}

/// Decides how a local folder pasted or dropped into a clipboard item is handled.
///
/// On this computer's clipboard (`local == true`), the folder's path is quoted for the shell of `style` and inserted
/// into the text without error (matching a local terminal), unless it is empty or holds a control character (refused
/// as [`FolderPaste::Unsafe`], matching [`dogr_term::paste::quote_paths`]). On another machine's clipboard
/// (`local == false`), folders cannot be uploaded and local paths do not work there, so it returns
/// [`FolderPaste::RemoteRefused`].
///
/// # Parameters
/// - `path`: the folder's path as text.
/// - `local`: whether the open clipboard belongs to this computer.
/// - `style`: how the clipboard machine's shell reads a path.
///
/// # Returns
/// The [`FolderPaste`] action to take.
// TEST:clipboard::tests[folder_paste_behaviour_depends_on_local_or_remote_clipboard]
pub fn folder_paste(path: &str, local: bool, style: PathStyle) -> FolderPaste {
    if !local {
        return FolderPaste::RemoteRefused;
    }
    if path.is_empty() || path.chars().any(char::is_control) {
        return FolderPaste::Unsafe;
    }
    FolderPaste::Insert(quote_for_shell(path, style))
}

/// The short name shown for a folder in a notice: its final path component, or the full path when it has none (for
/// example the filesystem root `/`).
///
/// # Parameters
/// - `path`: the folder's path.
///
/// # Returns
/// The label to display in notices.
// TEST:clipboard::tests[folder_paste_behaviour_depends_on_local_or_remote_clipboard]
pub fn folder_label(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// The full path of an attachment as the text names it: `<root>/<id>/files/<name>` with the machine's separator, quoted
/// the way its shell reads it when the path holds a space or another special character (only the root can: the name
/// and the id never do).
///
/// # Parameters
/// - `root`: the clipboard's folder on the machine.
/// - `id`: the item's id.
/// - `name`: the attachment's name.
/// - `style`: how the machine's shell reads a path.
///
/// # Returns
/// The text of the path.
// TEST:clipboard::tests[a_path_is_quoted_only_when_it_must]
pub fn path_text(root: &str, id: &str, name: &str, style: PathStyle) -> String {
    let path = match style {
        PathStyle::Unix => format!("{}/{id}/files/{name}", root.trim_end_matches('/')),
        PathStyle::Windows => format!("{}\\{id}\\files\\{name}", root.trim_end_matches('\\')),
    };
    quote_for_shell(&path, style)
}

/// Where the paths of the attachments stand in a text, each as one token.
///
/// A path that is written in the text without quotes counts only when no letter of a name or a separator touches it
/// on either side (so `.../a.png` does not count inside `.../a.png.txt`, while the full stop that ends a sentence after
/// it is no part of it); when two paths could match at one place, the longer one wins.
///
/// # Parameters
/// - `text`: the text.
/// - `paths`: each attachment's name and the text of its path ([`path_text`]).
///
/// # Returns
/// The byte range and the attachment's name of every path found, in the order of the text, never overlapping.
// TEST:clipboard::tests[the_paths_in_a_text_are_found_whole]
pub fn scan(text: &str, paths: &[(String, String)]) -> Vec<(Range<usize>, String)> {
    let mut found: Vec<(Range<usize>, String)> = Vec::new();
    for (name, path) in paths {
        if path.is_empty() {
            continue;
        }
        let quoted = path.starts_with(['\'', '"']);
        for (at, _) in text.match_indices(path.as_str()) {
            let end = at + path.len();
            let name_char = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '/' | '\\');
            let before = text[..at]
                .chars()
                .next_back()
                .is_some_and(|c| name_char(c) || c == '.');
            // After it, a dot counts only when a name goes on behind it (`a.png.txt`, not `a.png.`).
            let mut rest = text[end..].chars();
            let after = match rest.next() {
                Some('.') => rest.next().is_some_and(name_char),
                Some(c) => name_char(c),
                None => false,
            };
            if !quoted && (before || after) {
                continue;
            }
            found.push((at..end, name.clone()));
        }
    }
    // Earlier first, and at one place the longer first, then keep the ones that do not overlap a kept one.
    found.sort_by(|a, b| a.0.start.cmp(&b.0.start).then(b.0.end.cmp(&a.0.end)));
    let mut kept: Vec<(Range<usize>, String)> = Vec::new();
    for hit in found {
        if kept.last().is_none_or(|last| last.0.end <= hit.0.start) {
            kept.push(hit);
        }
    }
    kept
}

/// Writes other paths in place of the paths of a text (the "Save as new" of a conflict: the attachments move to the new
/// item's folder, so the text must name them there).
///
/// # Parameters
/// - `text`: the text.
/// - `found`: where the old paths are ([`scan`]).
/// - `new_path`: the new text of an attachment's path, by its name.
///
/// # Returns
/// The text with the paths replaced.
// TEST:clipboard::tests[the_paths_in_a_text_are_found_whole]
pub fn rewrite(
    text: &str,
    found: &[(Range<usize>, String)],
    new_path: &dyn Fn(&str) -> String,
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    for (range, name) in found {
        out.push_str(&text[from..range.start]);
        out.push_str(&new_path(name));
        from = range.end;
    }
    out.push_str(&text[from..]);
    out
}

/// Whether an attachment is a picture the preview can show (by its extension).
///
/// # Parameters
/// - `name`: the file's name.
// TEST:clipboard::tests[pictures_are_known_by_their_extension]
pub fn is_picture(name: &str) -> bool {
    let (_, ext) = split_extension(name);
    matches!(
        ext.to_lowercase().as_str(),
        ".png" | ".jpg" | ".jpeg" | ".gif" | ".webp" | ".bmp" | ".tif" | ".tiff"
    )
}

/// The item the editor shows, as plain data: what was saved, the attachments known now, and what a save or a discard
/// does to the files. The title and the text live in the editor's fields; they are passed in.
// TEST:clipboard::tests[a_save_keeps_only_the_attachments_the_text_names, a_discard_removes_what_was_added]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Draft {
    /// The item's id (a new item has one at once, so that its attachments have a folder).
    pub id: String,
    /// Whether the item is on the machine (it was opened, or saved once).
    pub saved: bool,
    /// The details as they were read or last saved.
    pub base: Meta,
    /// The text as it was read or last saved.
    pub base_text: String,
    /// Every attachment known: the saved ones and those added since, in the order they came.
    pub files: Vec<FileMeta>,
    /// The attachments in the item's folder that the saved item may not name: written since the last save, or no longer
    /// named by its text. Leaving the item removes them.
    pub added: Vec<String>,
    /// The attachments on their way (their names are taken, their paths show as waiting).
    pub pending: Vec<String>,
}

/// What a save writes and removes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavePlan {
    /// The item to write.
    pub item: Item,
    /// The attachments the item no longer names (to be removed from its folder when the item is left).
    pub remove: Vec<String>,
}

impl Draft {
    /// A draft of a saved item.
    ///
    /// # Parameters
    /// - `item`: the item.
    pub fn open(item: &Item) -> Draft {
        Draft {
            id: item.id.clone(),
            saved: true,
            base: item.meta.clone(),
            base_text: item.text.clone(),
            files: item.meta.files.clone(),
            added: Vec::new(),
            pending: Vec::new(),
        }
    }

    /// A draft of a new item that is not on the machine yet.
    ///
    /// # Parameters
    /// - `id`: its id ([`new_id`]).
    pub fn new(id: &str) -> Draft {
        Draft {
            id: id.to_owned(),
            saved: false,
            base: Meta::default(),
            base_text: String::new(),
            files: Vec::new(),
            added: Vec::new(),
            pending: Vec::new(),
        }
    }

    /// Whether the title or the text differ from what was saved.
    ///
    /// # Parameters
    /// - `title`: the title field's text.
    /// - `text`: the editor's text.
    // TEST:clipboard::tests[a_save_keeps_only_the_attachments_the_text_names]
    pub fn is_dirty(&self, title: &str, text: &str) -> bool {
        title.trim() != self.base.title || text != self.base_text
    }

    /// The names in use: the known attachments and those on their way.
    pub fn taken(&self) -> Vec<String> {
        self.files
            .iter()
            .map(|file| file.name.clone())
            .chain(self.pending.iter().cloned())
            .collect()
    }

    /// The paths the editor looks for in its text: every known attachment and every one on its way.
    ///
    /// # Parameters
    /// - `root`: the clipboard's folder on the machine.
    /// - `style`: how the machine's shell reads a path.
    ///
    /// # Returns
    /// Each name with the text of its path, for [`scan`].
    pub fn paths(&self, root: &str, style: PathStyle) -> Vec<(String, String)> {
        self.taken()
            .into_iter()
            .map(|name| {
                let path = path_text(root, &self.id, &name, style);
                (name, path)
            })
            .collect()
    }

    /// Notes an attachment that has reached the machine.
    ///
    /// # Parameters
    /// - `file`: its details.
    pub fn arrived(&mut self, file: FileMeta) {
        self.pending.retain(|name| *name != file.name);
        self.added.push(file.name.clone());
        self.files.retain(|known| known.name != file.name);
        self.files.push(file);
    }

    /// What a save writes: the title and the text, the attachments the text still names, and the removal of every other
    /// attachment known here or on the machine.
    ///
    /// # Parameters
    /// - `title`: the title field's text.
    /// - `text`: the editor's text.
    /// - `named`: the names of the attachments whose paths are in the text ([`scan`]).
    /// - `now`: the clock, in milliseconds since 1970.
    /// - `on_disk`: the details on the machine now (`None` when the item is not there): its pin is kept, since a pin from
    ///   the list does not touch an open editor, and its attachments that the text does not name are removed.
    // TEST:clipboard::tests[a_save_keeps_only_the_attachments_the_text_names]
    pub fn finish(
        &self,
        title: &str,
        text: &str,
        named: &[String],
        now: u64,
        on_disk: Option<&Meta>,
    ) -> SavePlan {
        let mut every: Vec<FileMeta> = self.files.clone();
        for file in on_disk.map_or(&[][..], |meta| meta.files.as_slice()) {
            if !every.iter().any(|known| known.name == file.name) {
                every.push(file.clone());
            }
        }
        let (kept, gone): (Vec<FileMeta>, Vec<FileMeta>) = every
            .into_iter()
            .partition(|file| named.contains(&file.name));
        let base = on_disk.unwrap_or(&self.base);
        let created = if self.saved && base.created > 0 {
            base.created
        } else {
            now
        };
        SavePlan {
            item: Item {
                id: self.id.clone(),
                meta: Meta {
                    version: META_VERSION,
                    title: title.trim().to_owned(),
                    pinned: base.pinned,
                    created,
                    updated: next_updated(base.updated, now),
                    files: kept,
                },
                text: text.to_owned(),
            },
            remove: gone.into_iter().map(|file| file.name).collect(),
        }
    }

    /// Whether a save would write over a change made elsewhere: the item was saved, and its details on the machine are
    /// not the ones this draft read (another window saved it, or removed it).
    ///
    /// # Parameters
    /// - `on_disk`: the details on the machine now.
    // TEST:clipboard::tests[a_save_keeps_only_the_attachments_the_text_names]
    pub fn conflicts(&self, on_disk: Option<&Meta>) -> bool {
        self.saved && on_disk.is_none_or(|meta| meta.updated != self.base.updated)
    }

    /// Takes in a save that went through: what was written is now what the draft compares with.
    ///
    /// # Parameters
    /// - `item`: the item that was written.
    /// - `unnamed`: the attachments it no longer names that are still in its folder. They stay known, so that their paths
    ///   are found again when an undo brings them back.
    pub fn saved_as(&mut self, item: &Item, unnamed: &[String]) {
        let aside: Vec<FileMeta> = self
            .files
            .iter()
            .filter(|file| unnamed.contains(&file.name))
            .cloned()
            .collect();
        self.id = item.id.clone();
        self.saved = true;
        self.base = item.meta.clone();
        self.base_text = item.text.clone();
        self.files = item.meta.files.clone();
        self.files.extend(aside);
        self.added = unnamed.to_vec();
    }

    /// The attachments a discard removes: those written since the last save that the saved item does not name.
    // TEST:clipboard::tests[a_discard_removes_what_was_added]
    pub fn leftovers(&self) -> Vec<String> {
        self.added
            .iter()
            .filter(|name| !self.base.files.iter().any(|file| file.name == **name))
            .cloned()
            .collect()
    }
}

/// How old an item looks on its row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Age {
    /// Less than a minute.
    Now,
    /// That many minutes (1 to 59).
    Minutes(u64),
    /// That many hours (1 to 23).
    Hours(u64),
    /// That many days.
    Days(u64),
}

/// The age of an item. It is counted back from now, so it needs no time zone (a time of day would).
///
/// # Parameters
/// - `updated`: when the item was saved, in milliseconds since 1970.
/// - `now`: the clock, in the same unit.
// TEST:clipboard::tests[the_age_is_counted_back_from_now]
pub fn age(updated: u64, now: u64) -> Age {
    let minutes = now.saturating_sub(updated) / 60_000;
    match minutes {
        0 => Age::Now,
        1..=59 => Age::Minutes(minutes),
        60..=1439 => Age::Hours(minutes / 60),
        _ => Age::Days(minutes / 1440),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An item with a title, a text, a pin and a save time.
    fn item(id: &str, title: &str, text: &str, pinned: bool, updated: u64) -> Item {
        Item {
            id: id.to_owned(),
            meta: Meta {
                title: title.to_owned(),
                pinned,
                updated,
                ..Meta::default()
            },
            text: text.to_owned(),
        }
    }

    #[test]
    fn the_details_are_read_and_written() {
        let mut one = item("0a1b2c3d", "Review", "see", true, 7);
        one.meta.files.push(FileMeta {
            name: "a.png".into(),
            original: "a b.png".into(),
            size: 3,
        });
        let back = Item::read(&one.id, &one.meta_bytes(), b"see");
        assert_eq!(back, one);
        // A damaged file keeps the text; a file of an older or newer kind keeps what it can.
        let broken = Item::read("0a1b2c3d", b"{nope", b"text \xff");
        assert_eq!(broken.meta, Meta::default());
        assert_eq!(broken.text, "text \u{fffd}");
        let partial = Item::read("0a1b2c3d", br#"{"title":"x","other":1}"#, b"");
        assert_eq!(partial.meta.title, "x");
        assert_eq!(partial.meta.version, 1);
    }

    #[test]
    fn a_row_shows_the_title_or_the_first_line() {
        let (root, unix) = ("/h/.dogr/clipboard", PathStyle::Unix);
        let titled = item("1", " Review ", "\n line one\nline two\n", false, 0);
        assert_eq!(titled.headline(root, unix), "Review");
        assert_eq!(titled.excerpt(root, unix), "line one\nline two");
        let plain = item("2", "", "\n line one\nline two\n", false, 0);
        assert_eq!(plain.headline(root, unix), "line one");
        assert_eq!(plain.excerpt(root, unix), "line two");
        assert_eq!(item("3", "", "  ", false, 0).headline(root, unix), "");
        // The path of an attachment is shown as its name; other paths stay as they are.
        let mut with_file = item(
            "0a1b2c3d",
            "",
            "look /h/.dogr/clipboard/0a1b2c3d/files/a.png\nand /tmp/x.png",
            false,
            0,
        );
        with_file.meta.files.push(FileMeta {
            name: "a.png".into(),
            original: "a.png".into(),
            size: 3,
        });
        assert_eq!(with_file.headline(root, unix), "look a.png");
        assert_eq!(with_file.excerpt(root, unix), "and /tmp/x.png");
        // On another machine's folder the same path is not an attachment of this list.
        assert_eq!(
            with_file.headline("/other", unix),
            "look /h/.dogr/clipboard/0a1b2c3d/files/a.png"
        );
    }

    #[test]
    fn search_looks_at_the_title_and_the_text() {
        let one = item("1", "Code Review", "be strict", false, 0);
        assert!(one.matches(""));
        assert!(one.matches(" review "));
        assert!(one.matches("STRICT"));
        assert!(!one.matches("lenient"));
    }

    #[test]
    fn pinned_items_come_first_and_the_oldest_unpinned_go() {
        let mut items = vec![
            item("00000001", "", "", false, 5),
            item("00000002", "", "", true, 1),
            item("00000003", "", "", false, 9),
        ];
        order(&mut items);
        let ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["00000002", "00000003", "00000001"]);
        // Two over the limit: the two oldest unpinned go, never a pinned one or the one just saved.
        let mut many: Vec<Item> = (0..MAX_ITEMS as u64 + 2)
            .map(|n| item(&format!("{n:08x}"), "", "", n == 0, n))
            .collect();
        assert!(
            prune(&many, "00000001")
                .iter()
                .all(|id| id != "00000000" && id != "00000001")
        );
        assert_eq!(prune(&many, "00000001"), ["00000002", "00000003"]);
        many.truncate(MAX_ITEMS);
        assert!(prune(&many, "x").is_empty());
    }

    #[test]
    fn a_new_id_is_free() {
        let first = new_id(42, &[]);
        assert!(dogr_hc::clipboard::is_id(&first));
        let second = new_id(42, &[first.as_str()]);
        assert!(dogr_hc::clipboard::is_id(&second));
        assert_ne!(first, second);
        assert_ne!(new_id(1, &[]), new_id(2, &[]));
    }

    #[test]
    fn a_save_is_always_later() {
        assert_eq!(next_updated(5, 100), 100);
        assert_eq!(next_updated(100, 100), 101);
        assert_eq!(next_updated(200, 100), 201);
    }

    #[test]
    fn file_names_are_safe_for_a_shell() {
        assert_eq!(file_name("Screen Shot 2026.png"), "Screen-Shot-2026.png");
        assert_eq!(file_name("报告 (final).pdf"), "报告-final-.pdf");
        assert_eq!(file_name("a$(rm -rf).txt"), "a-rm-rf-.txt");
        assert_eq!(file_name(".hidden"), "hidden");
        assert_eq!(file_name("  "), "file");
        assert_eq!(file_name("it's;ok"), "it-s-ok");
        let long = format!("{}.png", "x".repeat(200));
        let cut = file_name(&long);
        assert_eq!(cut.chars().count(), NAME_LIMIT);
        assert!(cut.ends_with(".png"));
        // Every name made here passes the scripts' check.
        for original in ["Screen Shot.png", "报告.pdf", "--.png", "../x", "a\nb"] {
            assert!(
                dogr_hc::clipboard::is_file_name(&file_name(original)),
                "{original:?}"
            );
        }
        let taken = vec!["a.png".to_owned(), "a-2.png".to_owned()];
        assert_eq!(unique_name("a.png", &taken), "a-3.png");
        assert_eq!(unique_name("b.png", &taken), "b.png");
        assert_eq!(
            unique_name("Makefile", &["Makefile".to_owned()]),
            "Makefile-2"
        );
    }

    #[test]
    fn a_path_is_quoted_only_when_it_must() {
        let id = "0a1b2c3d";
        assert_eq!(
            path_text("/home/x/.dogr/clipboard", id, "a.png", PathStyle::Unix),
            "/home/x/.dogr/clipboard/0a1b2c3d/files/a.png"
        );
        assert_eq!(
            path_text(
                "/Users/J Doe/.dogr/clipboard/",
                id,
                "a.png",
                PathStyle::Unix
            ),
            "'/Users/J Doe/.dogr/clipboard/0a1b2c3d/files/a.png'"
        );
        assert_eq!(
            path_text("/home/o'neil/.dogr/clipboard", id, "a.png", PathStyle::Unix),
            r"'/home/o'\''neil/.dogr/clipboard/0a1b2c3d/files/a.png'"
        );
        assert_eq!(
            path_text(
                r"C:\Users\x\.dogr\clipboard",
                id,
                "a.png",
                PathStyle::Windows
            ),
            r"C:\Users\x\.dogr\clipboard\0a1b2c3d\files\a.png"
        );
        assert_eq!(
            path_text(
                r"C:\Users\J Doe\.dogr\clipboard",
                id,
                "a.png",
                PathStyle::Windows
            ),
            r#""C:\Users\J Doe\.dogr\clipboard\0a1b2c3d\files\a.png""#
        );
        // A home folder in another script needs no quotes.
        assert_eq!(
            path_text("/home/用户/.dogr/clipboard", id, "图.png", PathStyle::Unix),
            "/home/用户/.dogr/clipboard/0a1b2c3d/files/图.png"
        );
    }

    #[test]
    fn the_paths_in_a_text_are_found_whole() {
        let a = "/r/0a1b2c3d/files/a.png".to_owned();
        let long = "/r/0a1b2c3d/files/a.png.txt".to_owned();
        let quoted = "'/J Doe/0a1b2c3d/files/b.png'".to_owned();
        let paths = vec![
            ("a.png".to_owned(), a.clone()),
            ("a.png.txt".to_owned(), long.clone()),
            ("b.png".to_owned(), quoted.clone()),
        ];
        let text = format!("see {a} and {long}, {a}x and x{a} then {quoted}.\n{a}");
        let found = scan(&text, &paths);
        let names: Vec<&str> = found.iter().map(|(_, n)| n.as_str()).collect();
        assert_eq!(names, ["a.png", "a.png.txt", "b.png", "a.png"]);
        // The full stop of a sentence ends a path; a dot with a name behind it does not.
        let ends = scan(&format!("look at {a}. Then {a}.bak"), &paths);
        assert_eq!(ends.len(), 1);
        for (range, name) in &found {
            let path = &paths.iter().find(|(n, _)| n == name).unwrap().1;
            assert_eq!(&text[range.clone()], path);
        }
        // The paths can be written for another item.
        let moved = rewrite(&text, &found, &|name| format!("<{name}>"));
        assert_eq!(
            moved,
            format!("see <a.png> and <a.png.txt>, {a}x and x{a} then <b.png>.\n<a.png>")
        );
        assert!(scan("nothing", &paths).is_empty());
    }

    /// An attachment's details.
    fn file(name: &str) -> FileMeta {
        FileMeta {
            name: name.to_owned(),
            original: name.to_owned(),
            size: 1,
        }
    }

    #[test]
    fn a_save_keeps_only_the_attachments_the_text_names() {
        let mut saved = item("0a1b2c3d", "T", "old", false, 10);
        saved.meta.created = 3;
        saved.meta.files = vec![file("a.png"), file("b.png")];
        let mut draft = Draft::open(&saved);
        assert!(!draft.is_dirty("T ", "old"));
        assert!(draft.is_dirty("T", "new"));
        draft.pending.push("c.png".into());
        assert_eq!(draft.taken(), ["a.png", "b.png", "c.png"]);
        assert_eq!(
            draft.paths("/r", PathStyle::Unix)[2].1,
            "/r/0a1b2c3d/files/c.png"
        );
        draft.arrived(file("c.png"));
        assert!(draft.pending.is_empty());
        // The text names a and c: b goes, and so does a file another window added that the text does not name.
        let mut there = saved.meta.clone();
        there.pinned = true;
        there.files.push(file("d.png"));
        let plan = draft.finish(
            " New ",
            "text",
            &["a.png".into(), "c.png".into()],
            50,
            Some(&there),
        );
        let names: Vec<&str> = plan
            .item
            .meta
            .files
            .iter()
            .map(|f| f.name.as_str())
            .collect();
        assert_eq!(names, ["a.png", "c.png"]);
        assert_eq!(plan.remove, ["b.png", "d.png"]);
        assert_eq!(plan.item.meta.title, "New");
        // The pin on the machine is kept, the creation time too, and the save is later than the last one.
        assert!(plan.item.meta.pinned);
        assert_eq!(plan.item.meta.created, 3);
        assert_eq!(plan.item.meta.updated, 50);
        // A change made elsewhere, or a removal, is a conflict; the same details are not.
        assert!(!draft.conflicts(Some(&saved.meta)));
        let mut later = saved.meta.clone();
        later.updated = 11;
        assert!(draft.conflicts(Some(&later)));
        assert!(draft.conflicts(None));
        assert!(!Draft::new("11111111").conflicts(None));
        draft.saved_as(&plan.item, &plan.remove);
        assert!(!draft.is_dirty("New", "text"));
        // What the item no longer names goes when it is left, and until then keeps its name taken.
        assert_eq!(draft.leftovers(), ["b.png", "d.png"]);
        assert!(draft.taken().contains(&"b.png".to_owned()));
        // A new item gets its creation time now.
        let fresh = Draft::new("11111111").finish("", "x", &[], 70, None);
        assert_eq!((fresh.item.meta.created, fresh.item.meta.updated), (70, 70));
    }

    #[test]
    fn a_discard_removes_what_was_added() {
        let mut saved = item("0a1b2c3d", "", "x", false, 1);
        saved.meta.files = vec![file("a.png")];
        let mut draft = Draft::open(&saved);
        draft.arrived(file("b.png"));
        assert_eq!(draft.leftovers(), ["b.png"]);
        // An attachment that the saved item names stays.
        draft.added.push("a.png".into());
        assert_eq!(draft.leftovers(), ["b.png"]);
    }

    #[test]
    fn pictures_are_known_by_their_extension() {
        assert!(is_picture("a.PNG"));
        assert!(is_picture("photo.jpeg"));
        assert!(!is_picture("notes.txt"));
        assert!(!is_picture("png"));
    }

    #[test]
    fn folder_paste_behaviour_depends_on_local_or_remote_clipboard() {
        // Local Unix clipboard: plain paths stay bare, spaces/quotes/metacharacters are quoted.
        assert_eq!(
            folder_paste("/Users/me/project", true, PathStyle::Unix),
            FolderPaste::Insert("/Users/me/project".into())
        );
        assert_eq!(
            folder_paste("/Users/me/my project", true, PathStyle::Unix),
            FolderPaste::Insert("'/Users/me/my project'".into())
        );
        assert_eq!(
            folder_paste("/tmp/it's", true, PathStyle::Unix),
            FolderPaste::Insert(r"'/tmp/it'\''s'".into())
        );
        assert_eq!(
            folder_paste("/tmp/$HOME;rm", true, PathStyle::Unix),
            FolderPaste::Insert("'/tmp/$HOME;rm'".into())
        );
        assert_eq!(
            folder_paste("/Users/me/文档", true, PathStyle::Unix),
            FolderPaste::Insert("/Users/me/文档".into())
        );
        assert_eq!(
            folder_paste("/", true, PathStyle::Unix),
            FolderPaste::Insert("/".into())
        );
        // Local Windows clipboard: double-quoted only when needed.
        assert_eq!(
            folder_paste(r"C:\Users\me\project", true, PathStyle::Windows),
            FolderPaste::Insert(r"C:\Users\me\project".into())
        );
        assert_eq!(
            folder_paste(r"C:\Users\J Doe\project", true, PathStyle::Windows),
            FolderPaste::Insert(r#""C:\Users\J Doe\project""#.into())
        );
        // Empty paths and control characters are refused on a local clipboard (matching terminal paste).
        assert_eq!(folder_paste("", true, PathStyle::Unix), FolderPaste::Unsafe);
        assert_eq!(
            folder_paste("/tmp/a\nb", true, PathStyle::Unix),
            FolderPaste::Unsafe
        );
        assert_eq!(
            folder_paste("/tmp/a\x1bb", true, PathStyle::Unix),
            FolderPaste::Unsafe
        );
        // Remote clipboard always refuses local folders (they cannot be uploaded and local paths do not work there).
        assert_eq!(
            folder_paste("/Users/me/project", false, PathStyle::Unix),
            FolderPaste::RemoteRefused
        );
        assert_eq!(
            folder_paste("/tmp/a\nb", false, PathStyle::Unix),
            FolderPaste::RemoteRefused
        );
        // Folder labels fall back to the full path when there is no final component.
        assert_eq!(folder_label(Path::new("/Users/me/project")), "project");
        assert_eq!(folder_label(Path::new("/")), "/");
    }

    #[test]
    fn the_age_is_counted_back_from_now() {
        let now = 10 * 86_400_000;
        assert_eq!(age(now - 59_000, now), Age::Now);
        assert_eq!(age(now - 5 * 60_000, now), Age::Minutes(5));
        assert_eq!(age(now - 3 * 3_600_000, now), Age::Hours(3));
        assert_eq!(age(now - 2 * 86_400_000, now), Age::Days(2));
        // A save time in the future (a clock that went back) is "now".
        assert_eq!(age(now + 5, now), Age::Now);
    }
}
