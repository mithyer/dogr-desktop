//! The clipboard panel: the items of one machine's clipboard on the left, the open item on the right (a title, the text
//! and the attachments the text names). It reads and writes through a [`Store`], in the background, and tells the window
//! only what the window must do itself ([`ClipEvent`]: close, show a picture, paste into the chosen pane).
//!
//! The text is the one truth: an attachment is in the item exactly while its path is in the text. A path shows as one
//! underlined token (deleted whole, a click opens the file), derived from the text after every change; the chips under
//! the text list the same files. Files are written at once (the text needs their paths). There is no Save button: the
//! item is written a moment after the last change. The files no text names any more stay on disk until the item is left,
//! so that an undo can bring their paths back. See `docs/design.md`, "Clipboard".
//!
//! Every text is a key of the shared table; the words a person typed are data.
// TEST: the plain parts are in clipboard.rs and clip_store.rs; the panel is checked in a real window (docs/design.md, "Clipboard")
use crate::clip_bounds;
use crate::clip_store::{Listing, Store, file_meta};
use crate::clipboard::{self, Age, Draft, FolderPaste, Item, MAX_FILES, PathStyle, UNDO_MS};
use crate::i18n::{t, tf};
use crate::icons;
use crate::palette::Palette;
use dogr_term::paste::{self, Clip};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{
    InlineToken, InlineTokenContext, Input, InputContent, InputEvent, InputState, Textarea,
    TextareaState,
};
use gpui_kit::component::{Disableable, IconName, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

/// The key context of the panel (its Esc and save keys).
pub const CONTEXT: &str = "ClipboardPanel";

/// How many items the list must hold before the search field shows (as on the phone).
const SEARCH_FROM: usize = 6;

/// Width in logical pixels of the invisible grab strip centered on the list/editor divider.
const DIVIDER_GRAB: f32 = 9.0;

/// Width in logical pixels of the accent line shown when hovering the list/editor divider.
const DIVIDER_LINE: f32 = 2.0;

/// How long after the last change the open item is written, in milliseconds.
const AUTOSAVE_MS: u64 = 800;

/// The longest a quit or a dropped panel waits for the last write (another machine may not answer).
const FLUSH_WAIT: Duration = Duration::from_secs(2);

/// Drag payload emitted when the person drags the clipboard header to move the floating panel inside the main window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClipMoveDrag;

/// Drag payload emitted when dragging the internal divider between the item list and editor columns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ClipDividerDrag;

/// Empty drag ghost so GPUI shows no floating preview tile while moving the panel or dragging its divider.
struct NoGhost;

impl Render for NoGhost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

actions!(
    clipboard_panel,
    [
        /// Closes the panel (asks first when the open item has changes).
        CloseClipboard,
        /// Saves the open item.
        SaveClip
    ]
);

/// Binds the keys of the panel. Called once at start.
///
/// # Parameters
/// - `cx`: the application.
pub fn bind_keys(cx: &mut App) {
    let save = if cfg!(target_os = "macos") {
        "cmd-s"
    } else {
        "ctrl-s"
    };
    cx.bind_keys([
        KeyBinding::new("escape", CloseClipboard, Some(CONTEXT)),
        KeyBinding::new(save, SaveClip, Some(CONTEXT)),
    ]);
}

/// What the panel tells the window.
pub enum ClipEvent {
    /// The panel is done: take it away.
    Close,
    /// Show these picture bytes in the big preview (over the panel).
    Preview(Vec<u8>),
    /// Paste this text into the chosen pane (it is on the panel's machine), then close the panel.
    Paste(String),
    /// The person pressed the panel's title drag area at this window coordinate to start moving the floating panel.
    MoveStart(Point<Pixels>),
    /// The person double-clicked the panel's title drag area to restore the default centred size and position.
    ResetBounds,
    /// The person finished dragging (or reset) the internal list/editor divider to this preferred width in logical px.
    ListWidth(f32),
    /// The remembered saved item for `machine` changed (opened, saved, deleted, or pruned because it no longer exists).
    Selected {
        /// The machine's key (`""` for this computer, `<conn>|<machine>` for a remote machine).
        machine: String,
        /// The remembered item id, or `None` to clear the remembered selection for `machine`.
        item: Option<String>,
    },
}

/// One machine the panel can show.
pub struct ClipMachine {
    /// The machine's key (the same text as the window's machine keys).
    pub key: String,
    /// The name the window shows for it.
    pub title: String,
    /// Its clipboard; `None` when Dogr cannot run commands there.
    pub store: Option<Store>,
}

/// What the list knows about the clipboard of the machine shown.
enum Listed {
    /// Asked, no answer yet.
    Loading,
    /// The items.
    Ready(Listing),
    /// The machine did not answer, or the clipboard could not be read.
    Failed,
}

/// What a step away from the open item is going to: kept until what is typed has been written.
#[derive(Clone)]
enum Leave {
    /// Close the panel.
    Close,
    /// Open another item.
    Open(String),
    /// Start a new blank item.
    New,
    /// Show another machine's clipboard.
    Machine(usize),
}

/// The ways a save can go when the item changed elsewhere.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SaveMode {
    /// Check first; a change elsewhere stops the save and asks.
    Normal,
    /// Write over the change elsewhere.
    Overwrite,
    /// Keep the change elsewhere and save this text as a new item.
    AsNew,
}

/// What a save ended with.
// One value per save, moved once: a box would buy nothing.
#[allow(clippy::large_enum_variant)]
enum Saved {
    /// Written; the item as written, the list after it, and the new text when the paths moved to a new item.
    Done {
        /// The item as written.
        item: Item,
        /// The list after the save (and after the oldest items over the limit went).
        listing: Option<Listing>,
        /// The text to show when it changed (a save as a new item names the files in the new folder).
        text: Option<String>,
        /// The attachments the item no longer names that are still in its folder (removed when the item is left).
        unnamed: Vec<String>,
    },
    /// The item changed elsewhere since it was opened: nothing was written.
    Conflict,
}

/// A file that is to become an attachment.
enum Source {
    /// A file of this computer.
    Path(PathBuf),
    /// Bytes (a picture from the system clipboard).
    Bytes(Vec<u8>),
}

/// The line at the foot of the panel for a few seconds (a result, an error, or a deletion that can still be undone).
struct Notice {
    /// The words.
    text: SharedString,
    /// The item whose deletion the Undo button takes back.
    undo: Option<String>,
    /// The serial number, so that an older timer does not take a newer line away.
    serial: u64,
}

/// A deletion that waits for its Undo time to pass.
struct Deleting {
    /// The item.
    id: String,
    /// The clipboard it is in.
    store: Store,
    /// The serial number, so that the timer of an earlier deletion does not do this one.
    serial: u64,
    /// Whether this item was the remembered selection for its machine before deletion, so Undo restores it.
    was_selected: bool,
}

/// The panel.
pub struct ClipPanel {
    /// The colours of the theme.
    palette: Palette,
    /// The machines it can show, in the order of the window.
    machines: Vec<ClipMachine>,
    /// The machine shown (an index into `machines`).
    current: usize,
    /// The machine of the chosen pane: "Paste into pane" works only for an item of that machine.
    paste_machine: Option<String>,
    /// What the list knows.
    listed: Listed,
    /// Counts the machine switches, so that a late answer for an earlier machine is dropped.
    generation: u64,
    /// The search field (shown from [`SEARCH_FROM`] items).
    search: Entity<InputState>,
    /// The title field of the open item.
    title: Entity<InputState>,
    /// The text of the open item.
    text: Entity<TextareaState>,
    /// The open item; `None` when none is open.
    draft: Option<Draft>,
    /// A step away that waits for the item to be written (or for the answer to a question about that).
    leave: Option<Leave>,
    /// Whether the last save found a change made elsewhere (the bar asks what to do).
    conflict: bool,
    /// Whether the last save failed (the bar offers to try again).
    save_failed: bool,
    /// The wait after the last change before the item is written; a newer change replaces it.
    save_timer: Option<Task<()>>,
    /// Whether a save, a pin or a copy is running (another one waits).
    busy: bool,
    /// The line at the foot.
    notice: Option<Notice>,
    /// The timer of the line at the foot.
    notice_timer: Option<Task<()>>,
    /// The serial number of the newest line.
    notice_serial: u64,
    /// A deletion that can still be undone (its item is hidden from the list).
    deleting: Option<Deleting>,
    /// The panel's keyboard focus (for Esc and the save key).
    focus: FocusHandle,
    /// Preferred width of the left item-list column in logical pixels, clamped against [`Self::panel_width`] at draw.
    list_width: f32,
    /// Current outer width of the clipboard panel in logical pixels, kept in sync by `ui/clipboard_area.rs`.
    panel_width: f32,
    /// Whether the internal divider moved during the current drag and still needs to be persisted on release.
    divider_dirty: bool,
    /// Last opened saved item id per machine key, kept in sync with `Settings::clipboard_selected` so switching
    /// machines or reopening the clipboard restores what was shown.
    remembered: BTreeMap<String, String>,
    /// Saved item id waiting to be opened once the current machine's list finishes loading. Cleared immediately if the
    /// person starts a new draft or opens another item before the list arrives.
    pending_restore: Option<String>,
}

impl EventEmitter<ClipEvent> for ClipPanel {}

impl ClipPanel {
    /// Builds the panel and starts reading the clipboard of the machine shown first.
    ///
    /// # Parameters
    /// - `machines`: the machines it can show (at least one).
    /// - `current`: the machine to show first (the chosen pane's).
    /// - `paste_machine`: the key of the chosen pane's machine, when a pane is chosen.
    /// - `palette`: the colours.
    /// - `list_width`: preferred width of the left item-list column in logical pixels.
    /// - `panel_width`: initial outer width of the panel in logical pixels.
    /// - `remembered`: previously selected saved item id per machine key (from `settings.json`).
    /// - `window`: the window (the fields need it).
    /// - `cx`: the panel's context.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        machines: Vec<ClipMachine>,
        current: usize,
        paste_machine: Option<String>,
        palette: Palette,
        list_width: f32,
        panel_width: f32,
        remembered: BTreeMap<String, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> ClipPanel {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t("clipboard.search")));
        let title =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("clipboard.editor.titleLabel")));
        let text = cx.new(|cx| {
            TextareaState::new(window, cx).placeholder(t("clipboard.editor.textPlaceholder"))
        });
        cx.subscribe_in(&search, window, |_, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        cx.subscribe_in(&title, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::Change) {
                this.schedule_save(window, cx);
                cx.notify();
            }
        })
        .detach();
        // The tokens follow the text: every change finds the paths again (an undo, a paste, a typed letter).
        cx.subscribe_in(&text, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::Change) {
                this.refresh_tokens(cx);
                this.schedule_save(window, cx);
                cx.notify();
            }
        })
        .detach();
        let current = current.min(machines.len().saturating_sub(1));
        let pending_restore = machines
            .get(current)
            .and_then(|m| remembered.get(&m.key).cloned());
        let mut panel = ClipPanel {
            palette,
            machines,
            current,
            paste_machine,
            listed: Listed::Loading,
            generation: 0,
            search,
            title,
            text,
            draft: None,
            leave: None,
            conflict: false,
            save_failed: false,
            save_timer: None,
            busy: false,
            notice: None,
            notice_timer: None,
            notice_serial: 0,
            deleting: None,
            focus: cx.focus_handle(),
            list_width,
            panel_width: panel_width.max(1.0),
            divider_dirty: false,
            remembered,
            pending_restore,
        };
        panel.reload(cx);
        // The last words typed are written when the panel goes away, or the app quits, before the wait is over.
        cx.on_app_quit(|this, cx| {
            this.flush(cx);
            async {}
        })
        .detach();
        cx.on_release(|this, cx| this.flush(cx)).detach();
        panel
    }

    /// The machine key of the clipboard tab currently shown, or `None` when the machine list is empty.
    fn current_machine_key(&self) -> Option<String> {
        self.machines.get(self.current).map(|m| m.key.clone())
    }

    /// Updates the remembered saved item id for the current machine and emits [`ClipEvent::Selected`] when it changes.
    ///
    /// # Parameters
    /// - `item`: the saved item id to remember, or `None` to clear.
    /// - `cx`: the panel's context.
    fn remember_selected(&mut self, item: Option<String>, cx: &mut Context<Self>) {
        let Some(machine) = self.current_machine_key() else {
            return;
        };
        let changed = match &item {
            Some(id) => self.remembered.get(&machine) != Some(id),
            None => self.remembered.contains_key(&machine),
        };
        if !changed {
            return;
        }
        match &item {
            Some(id) => {
                self.remembered.insert(machine.clone(), id.clone());
            }
            None => {
                self.remembered.remove(&machine);
            }
        }
        cx.emit(ClipEvent::Selected { machine, item });
    }

    /// Updates the panel's known outer width so the left list column clamps cleanly when the panel resizes.
    ///
    /// # Parameters
    /// - `width`: current outer width in logical pixels.
    /// - `cx`: the panel's context.
    pub fn set_panel_width(&mut self, width: f32, cx: &mut Context<Self>) {
        let clamped = width.max(1.0);
        if (clamped - self.panel_width).abs() >= 0.5 {
            self.panel_width = clamped;
            cx.notify();
        }
    }

    /// Returns the preferred internal list column width in logical pixels.
    pub fn list_width(&self) -> f32 {
        self.list_width
    }

    /// Updates which machine's terminal is currently active behind this modeless floating panel so the "Paste into pane"
    /// button stays accurate when the person switches panes while the clipboard remains open.
    ///
    /// # Parameters
    /// - `machine`: the key of the chosen pane's machine, or `None` when no pane is chosen.
    /// - `cx`: the panel's context.
    pub fn set_paste_machine(&mut self, machine: Option<String>, cx: &mut Context<Self>) {
        if self.paste_machine != machine {
            self.paste_machine = machine;
            cx.notify();
        }
    }

    /// Gives the panel the keyboard (after it opens, and when the big preview over it closes). A field of the panel that
    /// has it keeps it: the window asks again whenever anything moved the keyboard, and the person may be typing.
    ///
    /// # Parameters
    /// - `window`: the window.
    /// - `cx`: the application.
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        if !self.focus.contains_focused(window, cx) {
            window.focus(&self.focus, cx);
        }
    }

    /// Takes in a new theme.
    ///
    /// # Parameters
    /// - `palette`: the colours.
    /// - `cx`: the panel's context.
    pub fn set_palette(&mut self, palette: Palette, cx: &mut Context<Self>) {
        self.palette = palette;
        cx.notify();
    }

    /// Asks to close the panel: at once, or after "Unsaved changes" is answered.
    ///
    /// # Parameters
    /// - `window`: the window.
    /// - `cx`: the panel's context.
    pub fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request(Leave::Close, window, cx);
    }

    /// The clipboard of the machine shown.
    fn store(&self) -> Option<Store> {
        self.machines
            .get(self.current)
            .and_then(|m| m.store.clone())
    }

    /// The list, when it has been read.
    fn listing(&self) -> Option<&Listing> {
        match &self.listed {
            Listed::Ready(listing) => Some(listing),
            _ => None,
        }
    }

    /// Reads the list of the machine shown again, in the background.
    ///
    /// # Parameters
    /// - `cx`: the panel's context.
    fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(store) = self.store() else {
            self.listed = Listed::Failed;
            cx.notify();
            return;
        };
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { store.list() })
                .await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.listed = match result {
                    Ok(listing) => Listed::Ready(listing),
                    Err(_) => Listed::Failed,
                };
                this.refresh_tokens(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Shows a line at the foot of the panel for a few seconds.
    ///
    /// # Parameters
    /// - `text`: the words.
    /// - `undo`: the item whose deletion an Undo button takes back, if any.
    /// - `cx`: the panel's context.
    fn notify_line(&mut self, text: SharedString, undo: Option<String>, cx: &mut Context<Self>) {
        self.notice_serial += 1;
        let serial = self.notice_serial;
        let wait = if undo.is_some() { UNDO_MS } else { 3_000 };
        self.notice = Some(Notice { text, undo, serial });
        self.notice_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(wait))
                .await;
            this.update(cx, |this, cx| {
                if this.notice.as_ref().is_some_and(|n| n.serial == serial) {
                    this.notice = None;
                    cx.notify();
                }
            })
            .ok();
        }));
        cx.notify();
    }

    /// Whether the open item has changes that are not saved (a new item that is still empty has none).
    ///
    /// # Parameters
    /// - `cx`: the panel's context (the fields are read).
    fn is_dirty(&self, cx: &App) -> bool {
        let Some(draft) = &self.draft else {
            return false;
        };
        let title = self.title.read(cx).value();
        let text = self.text.read(cx).value();
        if !draft.saved
            && title.trim().is_empty()
            && text.trim().is_empty()
            && draft.pending.is_empty()
        {
            return false;
        }
        draft.is_dirty(&title, &text) || !draft.pending.is_empty()
    }

    /// Steps away from the open item: at once when nothing is left to write, else as soon as it is written.
    ///
    /// # Parameters
    /// - `leave`: where to.
    /// - `window`: the window.
    /// - `cx`: the panel's context.
    fn request(&mut self, leave: Leave, window: &mut Window, cx: &mut Context<Self>) {
        self.leave = Some(leave);
        self.proceed(window, cx);
    }

    /// Takes the waiting step once the open item is written. Whatever holds it up (a running save or list change, a file
    /// on its way, a question) calls this again when it ends.
    ///
    /// # Parameters
    /// - `window`: the window.
    /// - `cx`: the panel's context.
    fn proceed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.leave.is_none() {
            return;
        }
        if self.busy || self.conflict || self.uploading() {
            cx.notify();
            return;
        }
        if self.is_dirty(cx) {
            self.save(SaveMode::Normal, window, cx);
            cx.notify();
            return;
        }
        if let Some(leave) = self.leave.take() {
            self.go(leave, window, cx);
        }
    }

    /// Whether a file of the open item is still on its way.
    fn uploading(&self) -> bool {
        self.draft.as_ref().is_some_and(|d| !d.pending.is_empty())
    }

    /// Whether the panel is showing a question about the open item.
    fn asking(&self) -> bool {
        self.conflict || self.save_failed || (self.leave.is_some() && self.uploading())
    }

    /// Gives up what is not written: goes where the person asked to, or reads the item again as it is on the machine.
    ///
    /// # Parameters
    /// - `window`: the window.
    /// - `cx`: the panel's context.
    fn discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.leave.take() {
            Some(leave) => self.go(leave, window, cx),
            None => {
                let id = self
                    .draft
                    .as_ref()
                    .filter(|d| d.saved)
                    .map(|d| d.id.clone());
                self.drop_draft(window, cx);
                // Opened again by the draw that follows the new list.
                self.pending_restore = id;
                self.listed = Listed::Loading;
            }
        }
        self.reload(cx);
        cx.notify();
    }

    /// Steps away from the open item without asking (its changes are dropped).
    ///
    /// # Parameters
    /// - `leave`: where to.
    /// - `window`: the window.
    /// - `cx`: the panel's context.
    fn go(&mut self, leave: Leave, window: &mut Window, cx: &mut Context<Self>) {
        self.leave = None;
        self.drop_draft(window, cx);
        match leave {
            Leave::Close => {
                self.finish_deleting();
                cx.emit(ClipEvent::Close);
            }
            Leave::Open(id) => {
                self.pending_restore = None;
                if self.open_item(&id, true, window, cx) {
                    self.remember_selected(Some(id), cx);
                }
            }
            Leave::New => {
                self.pending_restore = None;
                self.start_new(window, cx);
            }
            Leave::Machine(index) => {
                self.finish_deleting();
                self.current = index.min(self.machines.len().saturating_sub(1));
                self.pending_restore = self
                    .current_machine_key()
                    .and_then(|key| self.remembered.get(&key).cloned());
                self.generation += 1;
                self.listed = Listed::Loading;
                self.reload(cx);
            }
        }
        cx.notify();
    }

    /// Closes the open item and removes, in the background, the files it added that no saved text names (and its
    /// folder when it was never saved).
    ///
    /// # Parameters
    /// - `window`: the window.
    /// - `cx`: the panel's context.
    fn drop_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Questions and waits belong to the item that goes.
        self.conflict = false;
        self.save_failed = false;
        self.save_timer = None;
        let Some(draft) = self.draft.take() else {
            return;
        };
        self.title
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.text
            .update(cx, |state, cx| state.set_value("", window, cx));
        let leftovers = draft.leftovers();
        if draft.saved && leftovers.is_empty() {
            return;
        }
        if let (Some(store), Some(root)) = (self.store(), self.listing().map(|l| l.root.clone())) {
            cx.background_executor()
                .spawn(async move { forget(&store, &root, &draft.id, &leftovers) })
                .detach();
        }
    }

    /// Opens an item of the list in the editor.
    ///
    /// # Parameters
    /// - `id`: the item.
    /// - `focus_editor`: when `true`, moves keyboard focus into the text editor; when `false` (used when restoring an
    ///   async list after focus has already moved to the background terminal), populates the editor without stealing
    ///   focus.
    /// - `window`: the window.
    /// - `cx`: the panel's context.
    ///
    /// # Returns
    /// `true` when the item existed in the loaded list and was opened; `false` otherwise.
    fn open_item(
        &mut self,
        id: &str,
        focus_editor: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(item) = self
            .listing()
            .and_then(|l| l.items.iter().find(|i| i.id == id))
            .cloned()
        else {
            return false;
        };
        self.draft = Some(Draft::open(&item));
        self.title.update(cx, |state, cx| {
            state.set_value(item.meta.title.clone(), window, cx)
        });
        self.text.update(cx, |state, cx| {
            state.set_value(item.text.clone(), window, cx)
        });
        self.refresh_tokens(cx);
        if focus_editor {
            self.text.update(cx, |state, cx| state.focus(window, cx));
        }
        true
    }

    /// Starts a new blank item and puts the keyboard in the text editor.
    ///
    /// # Parameters
    /// - `window`: the window.
    /// - `cx`: the panel's context.
    fn start_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(listing) = self.listing() else {
            return;
        };
        let taken: Vec<&str> = listing.items.iter().map(|i| i.id.as_str()).collect();
        let id = clipboard::new_id(seed(), &taken);
        self.draft = Some(Draft::new(&id));
        self.title
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.text
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.text.update(cx, |state, cx| state.focus(window, cx));
    }

    /// Finds the paths of the attachments in the text again and makes each one token.
    ///
    /// # Parameters
    /// - `cx`: the panel's context.
    fn refresh_tokens(&mut self, cx: &mut Context<Self>) {
        let (Some(draft), Some(listing)) = (&self.draft, self.listing()) else {
            return;
        };
        let paths = draft.paths(&listing.root, listing.style);
        let text = self.text.read(cx).value();
        let mut content = InputContent::new(text.clone());
        for (range, name) in clipboard::scan(&text, &paths) {
            let token = InlineToken::new(name, text[range.clone()].to_owned());
            match content.with_token(range, token) {
                Ok(next) => content = next,
                Err(_) => return,
            }
        }
        // A token that would cut the selection is set at the next change (the cursor moves on).
        self.text.update(cx, |state, cx| {
            let _ = state.set_tokens(content, cx);
        });
    }

    /// The attachments the text names now, in the order they first appear.
    ///
    /// # Parameters
    /// - `cx`: the panel's context.
    fn named(&self, cx: &App) -> Vec<String> {
        let (Some(draft), Some(listing)) = (&self.draft, self.listing()) else {
            return Vec::new();
        };
        let text = self.text.read(cx).value();
        let mut names: Vec<String> = Vec::new();
        for (_, name) in clipboard::scan(&text, &draft.paths(&listing.root, listing.style)) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        names
    }

    /// Adds what a paste or the system clipboard gave: files, or a picture.
    ///
    /// # Parameters
    /// - `clip`: what it gave (text is not handled here).
    /// - `window`: the window.
    /// - `cx`: the panel's context.
    fn attach_clip(&mut self, clip: Clip, window: &mut Window, cx: &mut Context<Self>) {
        match clip {
            Clip::Files(paths) => self.attach_paths(paths, window, cx),
            Clip::Picture(format, bytes) => {
                if let Some((extension, bytes)) = paste::picture_bytes(format, &bytes) {
                    let name = format!("paste-{}.{extension}", clipboard::now_ms());
                    self.attach(name, Source::Bytes(bytes), window, cx);
                }
            }
            Clip::Text(_) | Clip::Nothing => {}
        }
    }

    /// Adds paths from this computer (a drop, a paste, the + button).
    ///
    /// Regular files are attached to the item (copied locally or uploaded to another machine). Folders cannot be
    /// uploaded: on this computer's clipboard their shell-quoted path is inserted into the text without error
    /// (matching a local terminal), while on another machine's clipboard they are refused with a notice explaining why.
    ///
    /// # Parameters
    /// - `paths`: the files and folders.
    /// - `window`: the window.
    /// - `cx`: the panel's context.
    // TEST:clipboard::tests[folder_paste_behaviour_depends_on_local_or_remote_clipboard]
    fn attach_paths(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(store), Some(style)) = (self.store(), self.listing().map(|l| l.style)) else {
            return;
        };
        let local = store.is_local();
        for path in paths {
            if path.is_dir() {
                match clipboard::folder_paste(&path.to_string_lossy(), local, style) {
                    FolderPaste::Insert(quoted) => {
                        if self.draft.is_none() {
                            self.start_new(window, cx);
                        }
                        if self.draft.is_some() {
                            self.insert_path(&quoted, window, cx);
                        }
                    }
                    FolderPaste::Unsafe => {
                        self.notify_line(t("desktop.paste.unsafe"), None, cx);
                    }
                    FolderPaste::RemoteRefused => {
                        let label = clipboard::folder_label(&path);
                        self.notify_line(tf("desktop.clipboard.folder %@", &[&label]), None, cx);
                    }
                }
                continue;
            }
            let original = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            self.attach(original, Source::Path(path), window, cx);
        }
    }

    /// Adds one file: its path goes into the text at the cursor at once (as a waiting token), the file is written in
    /// the background, and the token becomes a live one when it is there (or goes again when it fails).
    ///
    /// # Parameters
    /// - `original`: the file's name where it came from.
    /// - `source`: the file.
    /// - `window`: the window.
    /// - `cx`: the panel's context.
    fn attach(
        &mut self,
        original: String,
        source: Source,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(store), Some((root, style))) = (
            self.store(),
            self.listing().map(|l| (l.root.clone(), l.style)),
        ) else {
            return;
        };
        if self.draft.is_none() {
            self.start_new(window, cx);
        }
        let limit = store.file_limit();
        let size = match &source {
            Source::Path(path) => std::fs::metadata(path).map(|m| m.len()).unwrap_or(u64::MAX),
            Source::Bytes(bytes) => bytes.len() as u64,
        };
        if size > limit {
            let megabytes = limit / 1_000_000;
            self.notify_line(
                tf(
                    "desktop.clipboard.cannotAdd %@ %lld",
                    &[&original, &megabytes],
                ),
                None,
                cx,
            );
            return;
        }
        let named = self.named(cx);
        let Some(draft) = self.draft.as_mut() else {
            return;
        };
        let waiting = draft.pending.iter().filter(|n| !named.contains(n)).count();
        if named.len() + waiting >= MAX_FILES {
            self.notify_line(
                tf("desktop.clipboard.tooMany %lld", &[&MAX_FILES]),
                None,
                cx,
            );
            return;
        }
        let name = clipboard::unique_name(&clipboard::file_name(&original), &draft.taken());
        draft.pending.push(name.clone());
        let id = draft.id.clone();
        self.insert_path(&clipboard::path_text(&root, &id, &name, style), window, cx);
        let job_store = store.clone();
        let job_name = name.clone();
        let job_id = id.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    match source {
                        Source::Path(path) => job_store.add_file(&job_id, &job_name, &path),
                        Source::Bytes(bytes) => job_store
                            .add_bytes(&job_id, &job_name, &bytes)
                            .map(|_| bytes.len() as u64),
                    }
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.arrived(&store, &root, &id, &name, &original, result, window, cx)
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Takes in a file that has been written (or failed).
    ///
    /// # Parameters
    /// - `store`: the clipboard it was written to.
    /// - `root`: the clipboard's folder.
    /// - `id`: the item it belongs to.
    /// - `name`: its name in the item.
    /// - `original`: its name where it came from.
    /// - `result`: its size, or why it failed.
    /// - `window`: the window.
    /// - `cx`: the panel's context.
    #[allow(clippy::too_many_arguments)]
    fn arrived(
        &mut self,
        store: &Store,
        root: &str,
        id: &str,
        name: &str,
        original: &str,
        result: Result<u64, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open = self
            .draft
            .as_ref()
            .is_some_and(|d| d.id == id && d.pending.iter().any(|n| n == name));
        if !open {
            // The item was left while the file was on its way: nothing names it, so it goes again.
            if result.is_ok() {
                let (store, root, id, name) = (
                    store.clone(),
                    root.to_owned(),
                    id.to_owned(),
                    name.to_owned(),
                );
                cx.background_executor()
                    .spawn(async move { forget(&store, &root, &id, &[name]) })
                    .detach();
            }
            return;
        }
        match result {
            Ok(size) => {
                if let Some(draft) = self.draft.as_mut() {
                    draft.arrived(file_meta(name, original, size));
                }
            }
            Err(_) => {
                if let Some(draft) = self.draft.as_mut() {
                    draft.pending.retain(|n| n != name);
                }
                self.remove_paths(name, window, cx);
                let megabytes = store.file_limit() / 1_000_000;
                self.notify_line(
                    tf(
                        "desktop.clipboard.cannotAdd %@ %lld",
                        &[&original, &megabytes],
                    ),
                    None,
                    cx,
                );
            }
        }
        self.refresh_tokens(cx);
        self.schedule_save(window, cx);
        self.proceed(window, cx);
        cx.notify();
    }

    /// Writes a path at the cursor, with a space on each side where a letter would touch it (a path glued to a word is
    /// not found as a path).
    ///
    /// # Parameters
    /// - `path`: the text of the path.
    /// - `window`: the window.
    /// - `cx`: the panel's context.
    fn insert_path(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.text.update(cx, |state, cx| {
            let text = state.value();
            let range = state.selected_range();
            let before = text[..range.start.min(text.len())].chars().next_back();
            let after = text[range.end.min(text.len())..].chars().next();
            let mut insert = String::new();
            if before.is_some_and(|c| !c.is_whitespace()) {
                insert.push(' ');
            }
            insert.push_str(path);
            if after.is_some_and(|c| !c.is_whitespace()) {
                insert.push(' ');
            }
            state.replace(insert, window, cx);
        });
        self.refresh_tokens(cx);
    }

    /// Removes every path of one attachment from the text (the remove button of its chip; a failed write).
    ///
    /// # Parameters
    /// - `name`: the attachment.
    /// - `window`: the window.
    /// - `cx`: the panel's context.
    fn remove_paths(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(draft), Some(listing)) = (&self.draft, self.listing()) else {
            return;
        };
        let paths = draft.paths(&listing.root, listing.style);
        let text = self.text.read(cx).value();
        let mut ranges: Vec<_> = clipboard::scan(&text, &paths)
            .into_iter()
            .filter(|(_, found)| found == name)
            .map(|(range, _)| range)
            .collect();
        // From the end, so the ranges still ahead keep their places.
        ranges.reverse();
        self.text.update(cx, |state, cx| {
            for range in ranges {
                state.set_selected_range(range, cx);
                state.replace("", window, cx);
            }
        });
        self.refresh_tokens(cx);
    }

    /// Opens an attachment: a picture in the big preview, another file with this computer's program for it (a file of
    /// another machine is fetched into a temporary folder first).
    ///
    /// # Parameters
    /// - `name`: the attachment.
    /// - `cx`: the panel's context.
    fn open_attachment(&mut self, name: &str, cx: &mut Context<Self>) {
        let (Some(draft), Some(store), Some(root)) = (
            &self.draft,
            self.store(),
            self.listing().map(|l| l.root.clone()),
        ) else {
            return;
        };
        if draft.pending.iter().any(|n| n == name) {
            return;
        }
        let (id, name) = (draft.id.clone(), name.to_owned());
        let picture = clipboard::is_picture(&name);
        if !picture && let Some(path) = store.local_path(&id, &name) {
            dogr_term::links::open(&dogr_term::links::Target::File(path));
            return;
        }
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let bytes = store.read(&root, &id, &name)?;
                    if picture {
                        return Ok((bytes, None));
                    }
                    // Another machine's file: a copy in this computer's temporary folder, opened from there.
                    let folder = paste::temp_base().join("dogr-clipboard").join(&id);
                    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
                    let path = folder.join(&name);
                    std::fs::write(&path, &bytes).map_err(|e| e.to_string())?;
                    Ok::<_, String>((Vec::new(), Some(path)))
                })
                .await;
            this.update(cx, |this, cx| match result {
                Ok((bytes, None)) => cx.emit(ClipEvent::Preview(bytes)),
                Ok((_, Some(path))) => {
                    dogr_term::links::open(&dogr_term::links::Target::File(path))
                }
                Err(_) => this.notify_line(t("desktop.clipboard.openFailed"), None, cx),
            })
            .ok();
        })
        .detach();
    }

    /// Writes the open item once nothing has changed for [`AUTOSAVE_MS`].
    ///
    /// # Parameters
    /// - `window`: the window.
    /// - `cx`: the panel's context.
    fn schedule_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save_timer = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(AUTOSAVE_MS))
                .await;
            this.update_in(cx, |this, window, cx| {
                // A change made elsewhere waits for the person's answer.
                if !this.conflict && this.is_dirty(cx) {
                    this.save(SaveMode::Normal, window, cx);
                }
            })
            .ok();
        }));
    }

    /// Saves the open item: after the wait, at the save key, before a step away, and for the answers to a question.
    ///
    /// # Parameters
    /// - `mode`: what to do about a change made elsewhere.
    /// - `window`: the window.
    /// - `cx`: the panel's context.
    fn save(&mut self, mode: SaveMode, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(draft) = self.draft.clone() else {
            return;
        };
        if !draft.pending.is_empty() {
            return;
        }
        let title = self.title.read(cx).value().to_string();
        let text = self.text.read(cx).value().to_string();
        // An item that was never saved and holds nothing is not written, as on the phone.
        if !draft.saved && title.trim().is_empty() && text.trim().is_empty() {
            return;
        }
        let (Some(store), Some(listing)) = (self.store(), self.listing()) else {
            self.save_failed = true;
            cx.notify();
            return;
        };
        let (root, style) = (listing.root.clone(), listing.style);
        let taken: Vec<String> = listing.items.iter().map(|i| i.id.clone()).collect();
        let named = self.named(cx);
        self.busy = true;
        self.conflict = false;
        let id = draft.id.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    write_item(
                        &store, &root, style, &draft, &title, &text, &named, &taken, mode,
                    )
                })
                .await;
            this.update_in(cx, |this, window, cx| this.saved(&id, result, window, cx))
                .ok();
        })
        .detach();
        cx.notify();
    }

    /// Takes in the end of a save.
    ///
    /// # Parameters
    /// - `id`: the item that was being written.
    /// - `result`: what the save did.
    /// - `window`: the window.
    /// - `cx`: the panel's context.
    fn saved(
        &mut self,
        id: &str,
        result: Result<Saved, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        // The item may have been deleted while it was written.
        let open = self.draft.as_ref().is_some_and(|d| d.id == id);
        match result {
            Ok(Saved::Done {
                item,
                listing,
                text,
                unnamed,
            }) => {
                if let Some(listing) = listing {
                    self.listed = Listed::Ready(listing);
                }
                if open {
                    self.save_failed = false;
                    if let Some(draft) = self.draft.as_mut() {
                        if text.is_some() {
                            *draft = Draft::open(&item);
                        } else {
                            draft.saved_as(&item, &unnamed);
                        }
                    }
                    // Only a save as a new item changes the text and the paths. Otherwise the field is left alone:
                    // this can run while an input method is composing in it.
                    if let Some(text) = text {
                        self.text
                            .update(cx, |state, cx| state.set_value(text, window, cx));
                        self.refresh_tokens(cx);
                    }
                    self.pending_restore = None;
                    self.remember_selected(Some(item.id.clone()), cx);
                    // What was typed while this save ran is written after another wait.
                    self.schedule_save(window, cx);
                }
            }
            Ok(Saved::Conflict) => self.conflict = open,
            Err(_) => self.save_failed = open,
        }
        // After a failure the step away waits for the answer in the bar.
        if !self.save_failed {
            self.proceed(window, cx);
        }
        cx.notify();
    }

    /// Writes what is not saved yet and tidies the item's folder, without any UI: the panel is being dropped or the app
    /// is quitting. Waits at most [`FLUSH_WAIT`].
    ///
    /// # Parameters
    /// - `cx`: the app (the fields are read).
    fn flush(&mut self, cx: &App) {
        // A change made elsewhere is not written over without an answer.
        let dirty = !self.conflict && self.is_dirty(cx);
        let title = self.title.read(cx).value().to_string();
        let text = self.text.read(cx).value().to_string();
        let named = self.named(cx);
        let Some(mut draft) = self.draft.take() else {
            return;
        };
        let (Some(store), Some(listing)) = (self.store(), self.listing()) else {
            return;
        };
        let (root, style) = (listing.root.clone(), listing.style);
        let taken: Vec<String> = listing.items.iter().map(|i| i.id.clone()).collect();
        // A save still running has moved the details on: that is this panel's own change, not another window's.
        let mode = if self.busy {
            SaveMode::Overwrite
        } else {
            SaveMode::Normal
        };
        let (done, wait) = mpsc::channel();
        std::thread::spawn(move || {
            if dirty
                && let Ok(Saved::Done { item, unnamed, .. }) = write_item(
                    &store, &root, style, &draft, &title, &text, &named, &taken, mode,
                )
            {
                draft.saved_as(&item, &unnamed);
            }
            let leftovers = draft.leftovers();
            if !draft.saved || !leftovers.is_empty() {
                forget(&store, &root, &draft.id, &leftovers);
            }
            let _ = done.send(());
        });
        let _ = wait.recv_timeout(FLUSH_WAIT);
    }

    /// Runs a change of the list in the background (pin, duplicate) and shows the list it leaves.
    ///
    /// # Parameters
    /// - `done`: the line to show when it worked (`None`: no line).
    /// - `job`: the change; returns the list after it.
    /// - `cx`: the panel's context.
    fn change_list(
        &mut self,
        done: Option<SharedString>,
        job: impl FnOnce(&Store, &str, PathStyle) -> Result<Listing, String> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        let (Some(store), Some((root, style))) = (
            self.store(),
            self.listing().map(|l| (l.root.clone(), l.style)),
        ) else {
            return;
        };
        self.busy = true;
        let generation = self.generation;
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { job(&store, &root, style) })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                if this.generation == generation {
                    match result {
                        Ok(listing) => {
                            this.listed = Listed::Ready(listing);
                            if let Some(done) = done {
                                this.notify_line(done, None, cx);
                            }
                        }
                        Err(_) => this.notify_line(t("desktop.clipboard.failed"), None, cx),
                    }
                }
                // What waited for this change.
                this.schedule_save(window, cx);
                this.proceed(window, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Pins an item or takes its pin away (only its details are written, so an open editor of it does not conflict).
    ///
    /// # Parameters
    /// - `item`: the item.
    /// - `cx`: the panel's context.
    fn toggle_pin(&mut self, item: &Item, window: &mut Window, cx: &mut Context<Self>) {
        let (id, fallback) = (item.id.clone(), item.meta.clone());
        self.change_list(
            None,
            move |store, root, _| {
                let mut meta = store.meta(root, &id)?.unwrap_or(fallback);
                meta.pinned = !meta.pinned;
                store.save_meta(&id, &meta)?;
                store.list()
            },
            window,
            cx,
        );
    }

    /// Makes a copy of an item, attachments included (the copy's text names the copy's files).
    ///
    /// # Parameters
    /// - `item`: the item.
    /// - `cx`: the panel's context.
    fn duplicate(&mut self, item: &Item, window: &mut Window, cx: &mut Context<Self>) {
        let item = item.clone();
        let taken: Vec<String> = self
            .listing()
            .map(|l| l.items.iter().map(|i| i.id.clone()).collect())
            .unwrap_or_default();
        self.change_list(
            Some(t("clipboard.toast.duplicated")),
            move |store, root, style| {
                let draft = Draft::open(&item);
                let named: Vec<String> = item.meta.files.iter().map(|f| f.name.clone()).collect();
                match write_item(
                    store,
                    root,
                    style,
                    &draft,
                    &item.meta.title,
                    &item.text,
                    &named,
                    &taken,
                    SaveMode::AsNew,
                )? {
                    Saved::Done {
                        listing: Some(listing),
                        ..
                    } => Ok(listing),
                    _ => store.list(),
                }
            },
            window,
            cx,
        );
    }

    /// Deletes an item after the Undo time (it leaves the list at once).
    ///
    /// # Parameters
    /// - `id`: the item.
    /// - `window`: the window.
    /// - `cx`: the panel's context.
    fn delete(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(store) = self.store() else {
            return;
        };
        self.finish_deleting();
        let was_selected = self
            .current_machine_key()
            .and_then(|key| self.remembered.get(&key))
            .is_some_and(|remembered| remembered == id);
        if self.pending_restore.as_deref() == Some(id) {
            self.pending_restore = None;
        }
        if was_selected {
            self.remember_selected(None, cx);
        }
        if self.draft.as_ref().is_some_and(|d| d.id == id) {
            self.drop_draft(window, cx);
        }
        self.notice_serial += 1;
        let serial = self.notice_serial;
        let owned = id.to_owned();
        self.deleting = Some(Deleting {
            id: owned.clone(),
            store,
            serial,
            was_selected,
        });
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(UNDO_MS))
                .await;
            // Still this deletion (not undone, not done by a later one): the item stays hidden until it is gone.
            let job = this
                .update(cx, |this, _| {
                    this.deleting
                        .as_ref()
                        .filter(|d| d.serial == serial)
                        .map(|d| (d.store.clone(), d.id.clone()))
                })
                .ok()
                .flatten();
            let Some((store, id)) = job else {
                return;
            };
            let _ = cx
                .background_executor()
                .spawn(async move { store.remove_item(&id) })
                .await;
            this.update(cx, |this, cx| {
                if this.deleting.as_ref().is_some_and(|d| d.serial == serial) {
                    this.deleting = None;
                    this.reload(cx);
                }
            })
            .ok();
        })
        .detach();
        self.notify_line(t("clipboard.toast.deleted"), Some(owned), cx);
    }

    /// Takes a deletion back (the Undo button).
    ///
    /// # Parameters
    /// - `cx`: the panel's context.
    fn undo_delete(&mut self, cx: &mut Context<Self>) {
        if let Some(deleting) = self.deleting.take()
            && deleting.was_selected
        {
            self.remember_selected(Some(deleting.id.clone()), cx);
            if self.draft.is_none() {
                self.pending_restore = Some(deleting.id);
            }
        }
        self.notice = None;
        cx.notify();
    }

    /// Does a waiting deletion now, in the background (the item leaves the list at once).
    fn finish_deleting(&mut self) {
        if let Some(deleting) = self.deleting.take() {
            let (store, id) = (deleting.store, deleting.id);
            if let Listed::Ready(listing) = &mut self.listed {
                listing.items.retain(|item| item.id != id);
            }
            std::thread::spawn(move || {
                let _ = store.remove_item(&id);
            });
        }
    }

    /// Copies a text to the system clipboard as plain text.
    ///
    /// # Parameters
    /// - `text`: the text.
    /// - `cx`: the panel's context.
    fn copy_text(&mut self, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.notify_line(t("common.copied"), None, cx);
    }

    /// Whether "Paste into pane" may run: the chosen pane is on the machine shown.
    fn can_paste(&self) -> bool {
        let key = self.machines.get(self.current).map(|m| m.key.as_str());
        key.is_some() && self.paste_machine.as_deref() == key
    }
}

/// Removes files an item no longer needs; when the item is not saved on the machine, its whole folder. A file the saved
/// item names stays (an undo brought its path back, or another window kept it).
///
/// # Parameters
/// - `store`: the clipboard.
/// - `root`: the clipboard's folder.
/// - `id`: the item.
/// - `names`: the files.
// TEST:clip_panel::tests[unnamed_files_stay_until_the_item_is_left]
fn forget(store: &Store, root: &str, id: &str, names: &[String]) {
    match store.meta(root, id) {
        Ok(None) => {
            let _ = store.remove_item(id);
        }
        Ok(Some(meta)) => {
            let gone: Vec<String> = names
                .iter()
                .filter(|name| !meta.files.iter().any(|file| file.name == **name))
                .cloned()
                .collect();
            let _ = store.remove_files(id, &gone);
        }
        Err(_) => {}
    }
}

/// A number that differs from call to call, for a new id.
fn seed() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64)
}

/// Writes an item (runs in the background): checks for a change made elsewhere, writes the text and the details,
/// reports the files the text no longer names (they are removed when the item is left, see [`forget`]), and drops the
/// oldest unpinned items over the limit.
///
/// # Parameters
/// - `store`: the clipboard.
/// - `root`: the clipboard's folder.
/// - `style`: how the machine's shell reads a path.
/// - `draft`: the item as the editor knows it.
/// - `title`: the title field's text.
/// - `text`: the text.
/// - `named`: the attachments the text names.
/// - `taken`: the ids in the list (a new item's id must be free).
/// - `mode`: what to do about a change made elsewhere.
///
/// # Returns
/// What was written, or that the item changed elsewhere; or why it failed.
#[allow(clippy::too_many_arguments)]
fn write_item(
    store: &Store,
    root: &str,
    style: PathStyle,
    draft: &Draft,
    title: &str,
    text: &str,
    named: &[String],
    taken: &[String],
    mode: SaveMode,
) -> Result<Saved, String> {
    let on_disk = store.meta(root, &draft.id)?;
    let now = clipboard::now_ms();
    let (item, unnamed, new_text) = match mode {
        SaveMode::Normal if draft.conflicts(on_disk.as_ref()) => return Ok(Saved::Conflict),
        SaveMode::AsNew => {
            // The files move to the new item's folder, so the text must name them there.
            let found = clipboard::scan(text, &draft.paths(root, style));
            let taken: Vec<&str> = taken.iter().map(String::as_str).collect();
            let id = clipboard::new_id(seed(), &taken);
            store.copy_files(root, &draft.id, &id, named)?;
            let moved = clipboard::rewrite(text, &found, &|name| {
                clipboard::path_text(root, &id, name, style)
            });
            let mut fresh = Draft::new(&id);
            fresh.files = draft
                .files
                .iter()
                .filter(|f| named.contains(&f.name))
                .cloned()
                .collect();
            let plan = fresh.finish(title, &moved, named, now, None);
            // The old item keeps what was saved; the files added for this text are not its own.
            if draft.saved && on_disk.is_some() {
                forget(store, root, &draft.id, &draft.leftovers());
            }
            (plan.item, Vec::new(), Some(moved))
        }
        _ => {
            let plan = draft.finish(title, text, named, now, on_disk.as_ref());
            (plan.item, plan.remove, None)
        }
    };
    store.save(&item)?;
    let listing = store.list().ok().map(|mut listing| {
        let gone = clipboard::prune(&listing.items, &item.id);
        for id in &gone {
            let _ = store.remove_item(id);
        }
        listing.items.retain(|i| !gone.contains(&i.id));
        listing
    });
    Ok(Saved::Done {
        item,
        listing,
        text: new_text,
        unnamed,
    })
}

/// The words for the age of an item.
///
/// # Parameters
/// - `age`: the age.
fn age_text(age: Age) -> SharedString {
    match age {
        Age::Now => t("clipboard.age.now"),
        Age::Minutes(n) => tf("clipboard.age.minutes %lld", &[&n]),
        Age::Hours(n) => tf("desktop.clipboard.age.hours %lld", &[&n]),
        Age::Days(n) => tf("desktop.clipboard.age.days %lld", &[&n]),
    }
}

impl ClipPanel {
    /// The row of machine buttons (only when there is more than one machine).
    ///
    /// # Parameters
    /// - `cx`: the panel's context.
    fn machine_row(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if self.machines.len() < 2 {
            return None;
        }
        let buttons = self.machines.iter().enumerate().map(|(i, machine)| {
            let button = Button::new(SharedString::from(format!("clip-machine-{i}")))
                .small()
                .label(SharedString::from(machine.title.clone()))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if i != this.current {
                        this.request(Leave::Machine(i), window, cx);
                    }
                }));
            if i == self.current {
                button.primary()
            } else {
                button.ghost()
            }
        });
        Some(
            h_flex()
                .id("clip-machines")
                .gap_1()
                .min_w_0()
                .overflow_x_scroll()
                .children(buttons),
        )
    }

    /// The left column: search, the items, the limit and the folder.
    ///
    /// # Parameters
    /// - `width`: clamped width in logical pixels for this frame.
    /// - `cx`: the panel's context.
    fn list_column(&self, width: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette.clone();
        let mut column = v_flex()
            .w(px(width))
            .flex_none()
            .h_full()
            .border_r_1()
            .border_color(p.border)
            .bg(p.chrome);
        let listing = match &self.listed {
            Listed::Loading => {
                return column
                    .child(self.quiet(t("common.loading")))
                    .into_any_element();
            }
            Listed::Failed => {
                let key = if self.store().is_none() {
                    "desktop.clipboard.none"
                } else {
                    "desktop.clipboard.loadFailed"
                };
                return column.child(self.quiet(t(key))).into_any_element();
            }
            Listed::Ready(listing) => listing,
        };
        let hidden = self.deleting.as_ref().map(|d| d.id.clone());
        let visible: Vec<&Item> = listing
            .items
            .iter()
            .filter(|item| Some(&item.id) != hidden.as_ref())
            .collect();
        if visible.len() >= SEARCH_FROM {
            column = column.child(
                div().p_2().child(
                    Input::new(&self.search)
                        .small()
                        .prefix(gpui_kit::component::Icon::new(IconName::Search).small()),
                ),
            );
        }
        let query = self.search.read(cx).value().to_string();
        let shown: Vec<&Item> = visible
            .iter()
            .copied()
            .filter(|item| item.matches(&query))
            .collect();
        let has_pins = shown.iter().any(|item| item.meta.pinned);
        let now = clipboard::now_ms();
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut last_pinned: Option<bool> = None;
        for (i, item) in shown.iter().enumerate() {
            if has_pins && last_pinned != Some(item.meta.pinned) {
                let key = if item.meta.pinned {
                    "clipboard.pinned"
                } else {
                    "clipboard.recent"
                };
                rows.push(
                    div()
                        .px_3()
                        .pt_2()
                        .pb_1()
                        .text_xs()
                        .text_color(p.muted)
                        .child(t(key))
                        .into_any_element(),
                );
            }
            last_pinned = Some(item.meta.pinned);
            rows.push(self.row(i, item, now, cx).into_any_element());
        }
        let body = if visible.is_empty() {
            self.quiet(t("desktop.clipboard.empty")).into_any_element()
        } else if shown.is_empty() {
            self.quiet(t("clipboard.noMatch")).into_any_element()
        } else {
            v_flex()
                .id("clip-rows")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .pb_2()
                .children(rows)
                .into_any_element()
        };
        column
            .child(body)
            .child(
                v_flex()
                    .p_2()
                    .gap_1()
                    .border_t_1()
                    .border_color(p.border)
                    .text_xs()
                    .text_color(p.dim)
                    .child(tf("clipboard.limit %lld", &[&clipboard::MAX_ITEMS]))
                    .child(
                        div()
                            .truncate()
                            .child(tf("desktop.clipboard.where %@", &[&listing.root])),
                    ),
            )
            .into_any_element()
    }

    /// A quiet line in the middle of an empty place.
    ///
    /// # Parameters
    /// - `text`: the words.
    fn quiet(&self, text: SharedString) -> impl IntoElement {
        div()
            .flex_1()
            .p_4()
            .text_sm()
            .text_color(self.palette.muted)
            .child(text)
    }

    /// One row of the list: the headline, the start of the text, the age and the attachments; its buttons show while the
    /// pointer is on it.
    ///
    /// # Parameters
    /// - `i`: its place in the list shown (for the element ids).
    /// - `item`: the item.
    /// - `now`: the clock.
    /// - `cx`: the panel's context.
    fn row(&self, i: usize, item: &Item, now: u64, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette.clone();
        let open = self.draft.as_ref().is_some_and(|d| d.id == item.id);
        // The row names an attachment by its file name, not by its long path in the clipboard's folder.
        let (root, style) = self.listing().map_or(("", PathStyle::Unix), |listing| {
            (listing.root.as_str(), listing.style)
        });
        let headline = item.headline(root, style);
        let headline = if headline.is_empty() {
            t("clipboard.card.attachmentsOnly")
        } else {
            SharedString::from(headline)
        };
        let excerpt = item.excerpt(root, style);
        let files = item.meta.files.len();
        let group = SharedString::from(format!("clip-row-{i}"));
        let id = item.id.clone();
        let (copy, pin, dup, del, fill) = (
            item.clone(),
            item.clone(),
            item.clone(),
            item.id.clone(),
            item.text.clone(),
        );
        let pinned = item.meta.pinned;
        let can_paste = self.can_paste();
        let buttons = h_flex()
            .gap_0p5()
            .flex_none()
            .opacity(0.0)
            .group_hover(group.clone(), |s| s.opacity(1.0))
            .when(can_paste, |row| {
                row.child(
                    Button::new(SharedString::from(format!("clip-fill-{i}")))
                        .ghost()
                        .xsmall()
                        .icon(IconName::ArrowRight)
                        .tooltip(t("desktop.clipboard.paste"))
                        .on_click(
                            cx.listener(move |_, _, _, cx| cx.emit(ClipEvent::Paste(fill.clone()))),
                        ),
                )
            })
            .child(
                Button::new(SharedString::from(format!("clip-copy-{i}")))
                    .ghost()
                    .xsmall()
                    .icon(IconName::Copy)
                    .tooltip(t("common.copy"))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.copy_text(copy.text.clone(), cx)),
                    ),
            )
            .child(
                Button::new(SharedString::from(format!("clip-pin-{i}")))
                    .ghost()
                    .xsmall()
                    .icon(icons::pin_icon())
                    .tooltip(t(if pinned {
                        "clipboard.card.unpin"
                    } else {
                        "clipboard.card.pin"
                    }))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.toggle_pin(&pin, window, cx)),
                    ),
            )
            .child(
                Button::new(SharedString::from(format!("clip-dup-{i}")))
                    .ghost()
                    .xsmall()
                    .icon(IconName::Plus)
                    .tooltip(t("clipboard.card.duplicate"))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.duplicate(&dup, window, cx)),
                    ),
            )
            .child(
                Button::new(SharedString::from(format!("clip-del-{i}")))
                    .ghost()
                    .xsmall()
                    .icon(icons::trash_icon())
                    .tooltip(t("clipboard.card.delete"))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.delete(&del, window, cx)),
                    ),
            );
        h_flex()
            .group(group)
            .mx_1()
            .px_2()
            .py_1p5()
            .gap_1()
            .items_start()
            .rounded_md()
            .when(open, |row| row.bg(p.selected))
            .when(!open, |row| row.hover(|s| s.bg(p.hover)))
            .child(
                v_flex()
                    .id(SharedString::from(format!("clip-open-{i}")))
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let open = this.draft.as_ref().is_some_and(|d| d.id == id);
                        if !open {
                            this.request(Leave::Open(id.clone()), window, cx);
                        }
                    }))
                    .child(
                        h_flex()
                            .gap_1()
                            .items_center()
                            .when(pinned, |line| {
                                line.child(
                                    div()
                                        .flex_none()
                                        .text_color(p.accent)
                                        .child(icons::pin_icon().size_3()),
                                )
                            })
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(p.foreground)
                                    .child(headline),
                            ),
                    )
                    .when(!excerpt.is_empty(), |col| {
                        col.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(p.muted)
                                .child(SharedString::from(excerpt.replace('\n', " "))),
                        )
                    })
                    .child(
                        h_flex()
                            .gap_2()
                            .text_xs()
                            .text_color(p.dim)
                            .child(age_text(clipboard::age(item.meta.updated, now)))
                            .when(files > 0, |line| {
                                line.child(
                                    h_flex()
                                        .gap_0p5()
                                        .items_center()
                                        .child(icons::paperclip_icon().size_3())
                                        .child(SharedString::from(files.to_string())),
                                )
                            }),
                    ),
            )
            .child(buttons)
    }

    /// The right column: the open item, or a hint.
    ///
    /// # Parameters
    /// - `window`: the window.
    /// - `cx`: the panel's context.
    fn editor_column(&self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette.clone();
        let Some(draft) = &self.draft else {
            let key = if self.listing().is_some_and(|l| l.items.is_empty()) {
                "desktop.clipboard.empty"
            } else {
                "desktop.clipboard.pick"
            };
            return v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .items_center()
                .justify_center()
                .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                    this.attach_paths(paths.paths().to_vec(), window, cx);
                }))
                .child(div().text_sm().text_color(p.muted).child(t(key)))
                .into_any_element();
        };
        let waiting = !draft.pending.is_empty();
        let text_value = self.text.read(cx).value();
        let characters = text_value.chars().count();
        let panel = cx.entity().downgrade();
        let pending_names = draft.pending.clone();
        let token_palette = p.clone();
        let click_panel = panel.clone();
        let paste_panel = panel.clone();
        let textarea = Textarea::new(&self.text)
            .size_full()
            .h(relative(1.0))
            .token(move |ctx: &InlineTokenContext, _, _| {
                let name = ctx.token().id().to_string();
                let waiting = pending_names.contains(&name);
                let icon = if waiting {
                    gpui_kit::component::Icon::new(IconName::Loader)
                } else if clipboard::is_picture(&name) {
                    icons::picture_file_icon()
                } else {
                    icons::paperclip_icon()
                };
                let color = if waiting {
                    token_palette.muted
                } else {
                    token_palette.accent
                };
                h_flex()
                    .id("clip-token")
                    .h(ctx.line_height())
                    .max_w(ctx.available_width())
                    .gap_0p5()
                    .items_center()
                    .text_color(color)
                    .when(ctx.is_selected(), |token| token.bg(token_palette.selected))
                    .when(!waiting, |token| token.cursor_pointer())
                    .child(icon.size_3().flex_none())
                    .child(
                        div()
                            .min_w_0()
                            .text_ellipsis()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .underline()
                            .child(ctx.token().label().clone()),
                    )
            })
            .on_token_click(move |event, _, cx| {
                let name = event.token().id().to_string();
                click_panel
                    .update(cx, |panel, cx| panel.open_attachment(&name, cx))
                    .ok();
            })
            .on_paste(move |item, window, cx| match paste::read(item) {
                Clip::Text(_) | Clip::Nothing => false,
                clip => {
                    let panel = paste_panel.clone();
                    window.defer(cx, move |window, cx| {
                        panel
                            .update(cx, |panel, cx| panel.attach_clip(clip, window, cx))
                            .ok();
                    });
                    true
                }
            });
        let named = self.named(cx);
        let chips = named.iter().enumerate().map(|(i, name)| {
            let waiting = draft.pending.contains(name);
            let original = draft
                .files
                .iter()
                .find(|f| f.name == *name)
                .map(|f| f.original.clone())
                .filter(|o| !o.is_empty())
                .unwrap_or_else(|| name.clone());
            let icon = if waiting {
                gpui_kit::component::Icon::new(IconName::Loader)
            } else if clipboard::is_picture(name) {
                icons::picture_file_icon()
            } else {
                icons::paperclip_icon()
            };
            let (open_name, remove_name) = (name.clone(), name.clone());
            h_flex()
                .gap_1()
                .pl_2()
                .pr_0p5()
                .h(rems(1.6))
                .items_center()
                .rounded_md()
                .border_1()
                .border_color(p.border)
                .bg(p.raised)
                .text_xs()
                .text_color(if waiting { p.muted } else { p.foreground })
                .child(
                    h_flex()
                        .id(SharedString::from(format!("clip-chip-{i}")))
                        .gap_1()
                        .items_center()
                        .max_w(rems(14.0))
                        .when(!waiting, |chip| chip.cursor_pointer())
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.open_attachment(&open_name, cx)),
                        )
                        .child(icon.size_3().flex_none())
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .child(SharedString::from(original)),
                        )
                        .when(waiting, |chip| {
                            chip.child(
                                div()
                                    .text_color(p.dim)
                                    .child(t("desktop.clipboard.uploading")),
                            )
                        }),
                )
                .child(
                    Button::new(SharedString::from(format!("clip-chip-remove-{i}")))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Close)
                        .tooltip(t("common.remove"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.remove_paths(&remove_name, window, cx)
                        })),
                )
        });
        let full = named.len() >= MAX_FILES;
        let attachments = h_flex()
            .flex_wrap()
            .gap_1()
            .items_center()
            .child(
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .mr_1()
                    .child(t("clipboard.editor.attachments")),
            )
            .children(chips)
            .child(
                Button::new("clip-add-files")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Plus)
                    .tooltip(t("desktop.clipboard.addFiles"))
                    .disabled(full)
                    .on_click(cx.listener(|_, _, window, cx| {
                        let paths = cx.prompt_for_paths(PathPromptOptions {
                            files: true,
                            directories: false,
                            multiple: true,
                            prompt: None,
                        });
                        cx.spawn_in(window, async move |this, cx| {
                            if let Ok(Ok(Some(paths))) = paths.await {
                                this.update_in(cx, |this, window, cx| {
                                    this.attach_paths(paths, window, cx)
                                })
                                .ok();
                            }
                        })
                        .detach();
                    })),
            )
            .when(named.is_empty(), |row| {
                row.child(
                    div()
                        .text_xs()
                        .text_color(p.dim)
                        .child(t("desktop.clipboard.dropHint")),
                )
            });
        let text_for_paste = text_value.to_string();
        let can_paste = self.can_paste();
        let head = h_flex()
            .gap_2()
            .items_center()
            .child(div().flex_1().min_w_0().child(Input::new(&self.title)))
            .child(
                Button::new("clip-paste")
                    .outline()
                    .small()
                    .icon(IconName::ArrowRight)
                    .label(t("desktop.clipboard.paste"))
                    .disabled(!can_paste || waiting)
                    .when(!can_paste, |b| b.tooltip(t("desktop.clipboard.pasteOther")))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(ClipEvent::Paste(text_for_paste.clone()))
                    })),
            );
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .p_3()
            .gap_2()
            .child(head)
            .children(self.question_bar(cx))
            .child(
                div()
                    .id("clip-text")
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .rounded_md()
                    .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(p.hover))
                    .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                        this.attach_paths(paths.paths().to_vec(), window, cx);
                    }))
                    .child(textarea),
            )
            .child(attachments)
            .child(
                div()
                    .text_xs()
                    .text_color(self.palette.dim)
                    .child(tf("clipboard.editor.count %lld", &[&characters])),
            )
            .into_any_element()
    }

    /// The bar that asks a question about the open item: a change made elsewhere, a save that failed, or a file still on
    /// its way while the person steps away.
    ///
    /// # Parameters
    /// - `cx`: the panel's context.
    ///
    /// # Returns
    /// The bar, or `None` when there is nothing to ask.
    fn question_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let p = self.palette.clone();
        let bar = |title: SharedString| {
            h_flex()
                .gap_2()
                .px_3()
                .py_2()
                .items_center()
                .rounded_md()
                .border_1()
                .border_color(p.blocked)
                .bg(p.raised)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.foreground)
                        .child(title),
                )
        };
        let leaving = self.leave.is_some();
        let discard = || {
            Button::new("clip-discard")
                .outline()
                .small()
                .label(t("clipboard.editor.discard"))
                .on_click(cx.listener(|this, _, window, cx| this.discard(window, cx)))
        };
        let row = if self.conflict {
            bar(t("desktop.clipboard.conflict"))
                .child(discard())
                .child(
                    Button::new("clip-overwrite")
                        .outline()
                        .small()
                        .label(t("desktop.clipboard.overwrite"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.save(SaveMode::Overwrite, window, cx)
                        })),
                )
                .child(
                    Button::new("clip-save-new")
                        .primary()
                        .small()
                        .label(t("desktop.clipboard.saveAsNew"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.save(SaveMode::AsNew, window, cx)
                        })),
                )
        } else if self.save_failed {
            bar(t("clipboard.editor.saveFailed"))
                .when(leaving, |row| row.child(discard()))
                .child(
                    Button::new("clip-retry")
                        .primary()
                        .small()
                        .label(t("clipboard.editor.save"))
                        .loading(self.busy)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.save(SaveMode::Normal, window, cx)
                        })),
                )
        } else if leaving && self.uploading() {
            bar(t("desktop.clipboard.uploading")).child(discard())
        } else {
            return None;
        };
        Some(row.when(leaving, |row| {
            row.child(
                Button::new("clip-leave-cancel")
                    .ghost()
                    .small()
                    .label(t("common.cancel"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.leave = None;
                        cx.notify();
                    })),
            )
        }))
    }

    /// The draggable vertical divider laid over the boundary between the item list and the editor. Double-clicking it
    /// resets the list column back to [`clip_bounds::DEFAULT_LIST_WIDTH`].
    ///
    /// # Parameters
    /// - `list_width`: current clamped width of the left list column in logical pixels.
    /// - `cx`: the panel's context.
    fn split_divider(&self, list_width: f32, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.palette;
        let name = SharedString::from("clip-split-divider");
        div()
            .id(name.clone())
            .group(name.clone())
            .absolute()
            .top_0()
            .h_full()
            .left(px(list_width - DIVIDER_GRAB / 2.0))
            .w(px(DIVIDER_GRAB))
            .cursor_col_resize()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.focus(window, cx);
                    if ev.click_count == 2 {
                        let next = clip_bounds::clamp_list_width(
                            clip_bounds::DEFAULT_LIST_WIDTH,
                            this.panel_width,
                        );
                        this.list_width = next;
                        this.divider_dirty = false;
                        cx.emit(ClipEvent::ListWidth(next));
                        cx.notify();
                    }
                }),
            )
            .on_drag(ClipDividerDrag, |_, _, _, cx| cx.new(|_| NoGhost))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .h_full()
                    .left(px((DIVIDER_GRAB - DIVIDER_LINE) / 2.0))
                    .w(px(DIVIDER_LINE))
                    .group_hover(name, |s| s.bg(p.accent)),
            )
            .into_any_element()
    }
}

impl Render for ClipPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Restore the last opened saved item once the machine's list is ready, without clobbering a draft the person
        // already started or stealing keyboard focus if focus has moved to the background terminal.
        if matches!(self.listed, Listed::Ready(_))
            && let Some(id) = self.pending_restore.take()
            && self.draft.is_none()
            && self.deleting.as_ref().is_none_or(|d| d.id != id)
        {
            let keep_focus = self.focus.contains_focused(window, cx);
            if !self.open_item(&id, keep_focus, window, cx) {
                // Prune a stale selection whose item was deleted externally or evicted past the limit.
                self.remember_selected(None, cx);
            }
        }
        // Persist the preferred list column width once an internal divider drag ends.
        if self.divider_dirty && !cx.has_active_drag() {
            self.divider_dirty = false;
            cx.emit(ClipEvent::ListWidth(self.list_width));
        }
        let p = self.palette.clone();
        let can_new = self.listing().is_some();
        let list_width = clip_bounds::clamp_list_width(self.list_width, self.panel_width);
        // Clicking New starts a blank item directly (owner's decision 2026-12-22: no "From system clipboard" menu).
        let new_button = Button::new("clip-new")
            .outline()
            .small()
            .icon(IconName::Plus)
            .label(t("clipboard.new"))
            .disabled(!can_new)
            .on_click(cx.listener(|this, _, window, cx| {
                this.request(Leave::New, window, cx);
            }));
        // The icon+title on the left and the flexible gap in the middle drag the floating panel without catching clicks
        // on the machine selector, New button or Close button.
        let drag_lead = h_flex()
            .id("clip-drag-lead")
            .gap_2()
            .py_2()
            .items_center()
            .cursor_grab()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    this.focus(window, cx);
                    if ev.click_count == 2 {
                        cx.emit(ClipEvent::ResetBounds);
                    } else {
                        cx.emit(ClipEvent::MoveStart(ev.position));
                    }
                }),
            )
            .on_drag(ClipMoveDrag, |_, _, _, cx| cx.new(|_| NoGhost))
            .child(
                div()
                    .flex_none()
                    .text_color(p.muted)
                    .child(icons::clipboard_icon().size_4()),
            )
            .child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.foreground)
                    .child(t("clipboard.title")),
            );
        let drag_spacer = div()
            .id("clip-drag-spacer")
            .flex_1()
            .self_stretch()
            .min_w(px(16.0))
            .cursor_grab()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    this.focus(window, cx);
                    if ev.click_count == 2 {
                        cx.emit(ClipEvent::ResetBounds);
                    } else {
                        cx.emit(ClipEvent::MoveStart(ev.position));
                    }
                }),
            )
            .on_drag(ClipMoveDrag, |_, _, _, cx| cx.new(|_| NoGhost));
        let header = h_flex()
            .gap_2()
            .px_3()
            .items_center()
            .border_b_1()
            .border_color(p.border)
            .child(drag_lead)
            .children(self.machine_row(cx))
            .child(drag_spacer)
            .child(div().py_1p5().child(new_button))
            .child(
                div().py_1p5().child(
                    Button::new("clip-close")
                        .ghost()
                        .small()
                        .icon(IconName::Close)
                        .tooltip(t("common.close"))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.request_close(window, cx)),
                        ),
                ),
            );
        let notice = self.notice.as_ref().map(|notice| {
            h_flex()
                .gap_2()
                .px_3()
                .py_1p5()
                .items_center()
                .border_t_1()
                .border_color(p.border)
                .text_xs()
                .text_color(p.foreground)
                .child(div().flex_1().min_w_0().child(notice.text.clone()))
                .when(notice.undo.is_some(), |line| {
                    line.child(
                        Button::new("clip-undo")
                            .ghost()
                            .xsmall()
                            .label(t("clipboard.toast.undo"))
                            .on_click(cx.listener(|this, _, _, cx| this.undo_delete(cx))),
                    )
                })
        });
        v_flex()
            .id("clipboard-panel")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.focus(window, cx)),
            )
            .on_action(cx.listener(|this, _: &CloseClipboard, window, cx| {
                if this.asking() {
                    // The first Esc only takes the question away.
                    this.leave = None;
                    this.conflict = false;
                    this.save_failed = false;
                    cx.notify();
                } else {
                    this.request_close(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &SaveClip, window, cx| {
                // The save key writes now instead of after the wait.
                if this.is_dirty(cx) {
                    this.save(SaveMode::Normal, window, cx);
                }
            }))
            .size_full()
            .rounded_lg()
            .border_1()
            .border_color(p.border)
            .bg(p.popover)
            .shadow_lg()
            .overflow_hidden()
            .child(header)
            .child(
                h_flex()
                    .id("clip-body")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .on_drag_move(cx.listener(
                        |this, event: &DragMoveEvent<ClipDividerDrag>, _window, cx| {
                            let pointer_x =
                                f32::from(event.event.position.x - event.bounds.origin.x);
                            let panel_w = f32::from(event.bounds.size.width).max(1.0);
                            this.panel_width = panel_w;
                            let next = clip_bounds::clamp_list_width(pointer_x, panel_w);
                            if (next - this.list_width).abs() >= 0.5 {
                                this.list_width = next;
                                this.divider_dirty = true;
                                cx.notify();
                            }
                        },
                    ))
                    .child(self.list_column(list_width, cx))
                    .child(self.editor_column(window, cx))
                    .child(self.split_divider(list_width, cx)),
            )
            .children(notice)
    }
}

#[cfg(test)]
mod tests {
    // Named one by one: the parent's `gpui_kit::*` carries a `test` attribute of its own.
    use super::{PathStyle, SaveMode, Saved, Store, forget, write_item};
    use crate::clip_store::file_meta;
    use crate::clipboard::Draft;

    /// A save keeps the files the text no longer names, so that an undo can bring their paths back; leaving the item
    /// removes them, but never one that the saved item names.
    #[test]
    fn unnamed_files_stay_until_the_item_is_left() {
        let scratch = std::env::temp_dir().join(format!("dogr-clip-leave-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&scratch);
        // Two folders down, as in real use: the store makes its parent private.
        let root = scratch.join(".dogr").join("clipboard");
        let store = Store::Local { root: root.clone() };
        let folder = root.to_string_lossy().into_owned();
        let style = PathStyle::Unix;
        let mut draft = Draft::new("0a1b2c3d");
        store.add_bytes(&draft.id, "a.txt", b"a").expect("add");
        draft.arrived(file_meta("a.txt", "a.txt", 1));
        let named = vec!["a.txt".to_owned()];
        let attached = root.join("0a1b2c3d").join("files").join("a.txt");
        let write = |draft: &Draft, text: &str, named: &[String]| {
            let saved = write_item(
                &store,
                &folder,
                style,
                draft,
                "",
                text,
                named,
                &[],
                SaveMode::Normal,
            );
            match saved.expect("save") {
                Saved::Done { item, unnamed, .. } => (item, unnamed),
                Saved::Conflict => panic!("conflict"),
            }
        };
        let (item, unnamed) = write(&draft, "with", &named);
        draft.saved_as(&item, &unnamed);
        // The path is cut: the file stays, and the draft still knows it.
        let (item, unnamed) = write(&draft, "without", &[]);
        draft.saved_as(&item, &unnamed);
        assert!(item.meta.files.is_empty());
        assert!(attached.exists());
        assert_eq!(draft.taken(), ["a.txt"]);
        // The path comes back (an undo), and the file is named again: leaving removes nothing.
        let (item, unnamed) = write(&draft, "with", &named);
        draft.saved_as(&item, &unnamed);
        assert_eq!(item.meta.files.len(), 1);
        forget(&store, &folder, &draft.id, &["a.txt".to_owned()]);
        assert!(attached.exists());
        // Cut again and leave: the file goes.
        let (item, unnamed) = write(&draft, "without", &[]);
        draft.saved_as(&item, &unnamed);
        forget(&store, &folder, &draft.id, &draft.leftovers());
        assert!(!attached.exists());
        let _ = std::fs::remove_dir_all(&scratch);
    }
}
