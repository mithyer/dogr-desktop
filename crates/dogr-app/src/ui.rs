//! The main window: three columns (machines, spaces, terminal) like the iPad app's landscape layout, on real data.
//!
//! The columns sit side by side (`columns_area`): the two dividers of the side columns drag between a lower and an upper
//! limit, each side column can be folded away (machines first, then spaces) and brought back with the square buttons in
//! the bottom corners of the dividers, and a narrow window hides machines first, then spaces (`layout`). What is shown
//! comes from the feed of a herdr-core connection (`dogr_hc::feed`): machines (the one the core runs on and the ones added with `hc machine add`), their spaces and
//! panes. What is chosen lives in `model::Model`. Choosing a pane attaches its terminal (once; the screen of an earlier
//! pane stays in memory while it exists) and shows it in the third column. A new space starts a shell with the labels
//! herdr-app and Collie read; an "x" closes a pane; a machine can be added in a panel (`add_panel`) and removed.
//!
//! The "chat" view of a pane is reserved: the switch is drawn but disabled (version 1 is the pure terminal, see
//! AGENTS.md).
//!
//! Every text is a key of the shared table (`i18n`), every colour a token of the theme (`palette`). Words that come
//! from the core or from a program (names, folders, titles, why a machine is unreachable) are shown as they are.
// TEST:model::tests, session::tests, add_panel::tests (the logic here is thin; the behaviour was checked live)
use crate::access_toast;
use crate::add_panel::{AddEvent, AddPanel};
use crate::agent_dots::{self, Dot, DotPlan, Level, Link, MAX_ROWS, Placed};
use crate::attached_io::{self, AttachedIo, Opened};
use crate::backend;
use crate::choice::ChoiceMemory;
use crate::commander::{self, Commanders};
use crate::dgrn_hosts::{self, FixedCore};
use crate::dgrs_tool;
use crate::i18n::{t, tf};
use crate::icons::{
    ROW_SIDE, branch_icon, commander_icon, fork_icon, pencil_icon, program_icon, swap_icon,
};
use crate::identity;
use crate::layout;
use crate::missing::GoneBook;
use crate::model::{Model, machine_key};
use crate::palette::{self, Palette};
use crate::pop_window::{self, ArrowDir, Hint, PopWindow};
use crate::pump::{self, Pumped};
use crate::quick_panel::QuickPanel;
use crate::reorder::{Carried, Over};
use crate::session;
use crate::settings::{self, Settings};
use crate::settings_panel::{PanelState, SettingsEvent, SettingsPanel, ThemeRow};
use crate::size_note::SizeNotes;
use crate::status_dot::DotShape;
use crate::store::{self, Store};
use crate::unseen::Unseen;
use crate::version_note;
use crate::workspaces::{self, Card, Child, Inputs, PaneRow, UrgentRow};
use crate::world_view::{
    MachineView, PaneView, TabView, WorkspaceView, WorldView, empty_world, no_documents,
};
use dogr_hc::agents::AgentBook;
use dogr_hc::facts::AgentStatus;
use dogr_hc::git::GitBook;
use dogr_shell::herdr::DocumentSnapshot;
use dogr_shell::{
    AttachmentHandle, BackendKind, CallOptions, ConnectionId, FolderAccess, LinkState, Machine,
    Origin, Pane, ScopedMachineId, StreamItem, World,
};
use dogr_term::fonts;
use dogr_term::paint::GridFont;
use dogr_term::restore::RestoreLimits;
use dogr_term::view::{
    Copied, CopyNote, FindChanged, FindRequested, FocusGained, PasteNote, PictureClicked,
    TerminalIo, TerminalView,
};
use dogr_term::vt::{OptionAsAlt, Theme as TerminalTheme, Vt};
use dogr_theme::catalog::Catalog;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::*;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

mod access_area;
mod app_update_area;
mod backends_area;
mod choice_area;
mod chrome_area;
mod clipboard_area;
mod columns_area;
mod commands_area;
mod community_area;
mod conversation_area;
mod core_update_area;
mod dgrm_area;
mod dgrn_area;
mod drag_area;
mod find_area;
mod float_area;
mod folder_area;
mod groups_area;
mod hollow_area;
mod hover_area;
mod layout_sync_area;
mod missing_area;
mod new_area;
mod notify_area;
mod preview_area;
mod remove_area;
mod rex_area;
mod rex_edit_area;
mod search_area;
mod seen_area;
mod setup_area;
mod spaces_area;
mod terminal_area;
mod tree_area;
pub use self::chrome_area::window_options;
use self::float_area::Float;
use self::hover_area::{AppTip as _, HoverState, Link as _};
use self::new_area::{MenuPage, NewForm};
use self::preview_area::Preview;
use self::spaces_area::{Page, info_row, info_text_row, selectable};
use self::terminal_area::PendingSplit;

/// Height of the thin bar at the top of each column, in logical pixels.
const BAR_HEIGHT: f32 = 36.0;

/// The diameter of a machine's round mark on its card, in logical pixels at a scale of 100 %.
const MACHINE_BADGE: f32 = 18.0;

/// The diameter of the machine's mark in the header of its details window, at a UI scale of 100 %.
const DETAILS_MARK: f32 = 28.0;

/// The height a pop window may take at a scale of 100 %, in logical pixels; the settings page, now with the scale
/// section, is about 770 high.
const POP_MAX_HEIGHT: f32 = 800.0;

/// The width of the settings dialog at a scale of 100 %, in logical pixels (wider since 2026-12-18: the backends table and
/// the machine rows need the room).
const SETTINGS_WIDTH: f32 = 720.0;

/// The width of a centred form (a new workspace, a new or an open worktree) at a scale of 100 %, in logical pixels.
const FORM_WIDTH: f32 = 440.0;

/// The width of a centred "remove it?" question at a scale of 100 %, in logical pixels.
const QUESTION_WIDTH: f32 = 380.0;

/// The window's rem size at a scale of 100 %, in logical pixels (the engine's own default).
const BASE_REM: f32 = 16.0;

/// The key under which the gear button's bounds are noted for the pop window (see [`DogrApp::track`]).
const GEAR_KEY: &str = "gear";

/// The key under which the machines column's `+` button's bounds are noted.
const ADD_KEY: &str = "add-machine";

/// How many noted bounds the map may hold before it is emptied (the elements note themselves again while painted).
const ANCHOR_LIMIT: usize = 512;
/// Space around a terminal's screen, in logical pixels.
const PADDING: f32 = 8.0;

actions!(
    dogr,
    [
        /// Opens the settings panel.
        OpenSettings,
        /// Makes the terminal text one point larger.
        FontLarger,
        /// Makes the terminal text one point smaller.
        FontSmaller,
        /// Puts the terminal text back to the default size.
        FontReset
    ]
);

/// Binds the keys of the window's commands. Called once at start.
///
/// The modifier is Cmd on macOS and Ctrl elsewhere. The plus key is bound twice because it needs Shift on most
/// keyboards, and the plain `=` key is what people press.
///
/// # Parameters
/// - `cx`: the application.
pub fn bind_keys(cx: &mut App) {
    // `KeyBinding::new` wants text that lives for the whole run, so the two spellings are written out.
    let [settings, larger, larger_plus, smaller, reset] = if cfg!(target_os = "macos") {
        ["cmd-,", "cmd-=", "cmd-+", "cmd--", "cmd-0"]
    } else {
        ["ctrl-,", "ctrl-=", "ctrl-+", "ctrl--", "ctrl-0"]
    };
    cx.bind_keys([
        KeyBinding::new(settings, OpenSettings, None),
        KeyBinding::new(larger, FontLarger, None),
        KeyBinding::new(larger_plus, FontLarger, None),
        KeyBinding::new(smaller, FontSmaller, None),
        KeyBinding::new(reset, FontReset, None),
    ]);
    pop_window::bind_keys(cx);
    preview_area::bind_keys(cx);
    search_area::bind_keys(cx);
    clipboard_area::bind_keys(cx);
    // Tab, Shift+Tab and Ctrl+C belong to the program in a terminal, not to the toolkit's focus movement.
    dogr_term::view::bind_keys(cx);
}

/// The key caps of the text size shortcuts (larger, smaller, reset), for the settings panel's hint.
fn shortcut_caps() -> [String; 3] {
    let m = if cfg!(target_os = "macos") {
        "Cmd"
    } else {
        "Ctrl"
    };
    [format!("{m}+="), format!("{m}+-"), format!("{m}+0")]
}

/// What the window needs to know from the start of the app, besides the connection.
pub struct Startup {
    /// The saved choices, as read from the settings folder.
    pub settings: Settings,
    /// The settings folder (`None` when the system gives no place for it: then nothing is saved).
    pub config_dir: Option<std::path::PathBuf>,
    /// Set when the settings file could not be read (it was kept as `settings.json.broken`).
    pub settings_broken: bool,
    /// Dogr's own names, order and splits, read from `workspace.json`.
    pub store: Store,
    /// Set when `workspace.json` could not be read (it was kept as `workspace.json.broken`).
    pub store_broken: bool,
    /// The themes to choose from.
    pub catalog: Catalog,
    /// The colours of the theme in use at the start (the environment can name another than the saved one).
    pub tokens: dogr_theme::Theme,
    /// The core this run is tied to (`DOGR_SESSION`, or an old saved "temporary session"), or `None` for an ordinary run
    /// that connects to the cores of the person's list (`crate::settings::fixed_core`).
    pub fixed: Option<FixedCore>,
}

/// A sentence about the settings file that the panel shows in red.
enum Notice {
    /// The file could not be read; the defaults are used.
    Broken,
    /// Saving failed, with the system's reason.
    SaveFailed(String),
}

/// A terminal of a pane that is attached to the window.
struct PaneTerminal {
    /// The view that draws the screen and takes the input.
    view: Entity<TerminalView>,
    /// Keeps the reader task alive.
    _reader: Task<()>,
    /// The attachment's calls (input, resize, leaving). Dropping the pane leaves the terminal; the program keeps running.
    handle: AttachmentHandle,
    /// Why the terminal ended or was lost, shown over its screen (data from the core, not a translated text).
    problem: Option<String>,
    /// Listens for a click on a picture in the terminal (ends with the pane).
    _picture: Subscription,
    /// Listens for the terminal copying text (a selection) to the clipboard (ends with the pane).
    _copied: Subscription,
    /// Listens for a copy of the stored history that failed (ends with the pane).
    _copy_note: Subscription,
    /// Listens for news about a paste of files or a picture: sending, done, refused (ends with the pane).
    _paste: Subscription,
    /// Listens for the find shortcut pressed in the terminal (ends with the pane).
    _find_asked: Subscription,
    /// Listens for a change of the terminal's search (a match found, one chosen), to draw the find page's count again.
    _find_changed: Subscription,
    /// Listens for the terminal gaining the keyboard focus, to tell the program (ends with the pane).
    _focus_gained: Subscription,
}

impl Drop for PaneTerminal {
    fn drop(&mut self) {
        // Leaving tells the core this viewer is gone; the program keeps running there.
        self.handle.detach();
    }
}

/// The root view of the main window.
pub struct DogrApp {
    /// What the columns show and what is chosen.
    model: Model,
    /// The colours of the theme.
    palette: Palette,
    /// The colours of the terminals.
    terminal_theme: TerminalTheme,
    /// The widths the person dragged the machines and spaces columns to (in memory only).
    side_widths: layout::Wanted,
    /// The widths the machines and the spaces column were drawn at in the frame being built, in logical pixels (the
    /// width of a column after the window and the drag are taken into account; 0 for a column that is folded away).
    /// The cards read it to know how many status dots fit in a row.
    column_px: (f32, f32),
    /// Which side columns the person folded away (kept in the settings file, `Settings::folded`).
    folded: layout::Folded,
    /// Where the pointer was last seen over the columns, in logical pixels from the window's top left corner (`None`
    /// before it came, and after it left the window). The fold and show buttons of the columns draw only while this
    /// place is in the zone they belong to ([`layout::zone_at`]).
    corner_pointer: Option<(f32, f32)>,
    /// The open connections as library handles, by connection id: each core's while it is linked (`ui/dgrn_area.rs`), and
    /// each Rex server's (`ui/rex_area.rs`). The one way to find what to ask about a machine or a pane (`crate::backend`).
    handles: backend::Handles,
    /// The base the cores' layout documents are joined onto (`ui/dgrn_area.rs`, `all_documents`): empty, because every
    /// core is a link of its own and brings its documents with it.
    documents: DocumentSnapshot,
    /// Owning cores with one layout write in progress, so edits for that session stay ordered.
    layout_writes: HashSet<String>,
    /// Retries durable layout edits after a transient write or connection failure.
    _layout_retry: Option<Task<()>>,
    /// Machines with a write of the "who looked at which terminal" records in progress (`ui/seen_area.rs`).
    seen_writes: HashSet<String>,
    /// When the records were last offered for writing, to keep a failing core from being asked at every frame.
    seen_flushed_at: Option<std::time::Instant>,
    /// Whether the run is tied to a scratch core (decides the shell a new space starts).
    scratch: bool,
    /// The core this run is tied to, if any: it is listed first like a saved record, and the person's own herdr-core
    /// records are left alone (`ui/dgrn_area.rs`, `core_hosts`).
    fixed: Option<FixedCore>,
    /// What the backends table of the settings knows: the last look at this computer and the install in progress
    /// (`ui/backends_area.rs`, rules in [`crate::backends`]).
    backends: crate::backends::BackendsState,
    /// What the same table knows of `dgrm`, the start command of the commander (`ui/dgrm_area.rs`, rules in
    /// [`crate::dgrm_tool`]).
    dgrm: crate::dgrm_tool::DgrmState,
    /// What the "Update now" button of herdr-core (the backends table) is doing (`ui/core_update_area.rs`).
    core_update: session::CoreUpdate,
    /// What the update of dogr-backend is doing, from the button of the backends table or of the reminder in the corner
    /// of the window (`ui/core_update_area.rs`).
    backend_update: session::CoreUpdate,
    /// The Rex servers of the person's list: their connections and what is known about each (`ui/rex_area.rs`).
    rex: rex_area::RexState,
    /// What the window expects while it edits the layout of Rex tabs (`ui/rex_edit_area.rs`).
    rex_edit: rex_edit_area::RexEdit,
    /// The cores of the person's list (herdr-core and dogr-backend sessions): their connections and what is known about each
    /// (`ui/dgrn_area.rs`).
    dgrn: dgrn_area::DgrnState,
    /// Core record id and kind awaited by the open Add panel's silent background start.
    pending_core_add: Option<(String, dgrn_hosts::CoreKind)>,
    /// Hidden core record created solely for the open Add panel; dropped on cancel/failure if still unused.
    temp_hidden_core: Option<String>,
    /// The terminals that are attached, by pane key.
    panes: HashMap<String, PaneTerminal>,
    /// Pane keys whose attach is running.
    attaching: HashSet<String>,
    /// Terminals that were made in this window and are not attached yet: this window sets their size once they are
    /// (see `DogrApp::made_here`).
    made_here: HashSet<String>,
    /// A terminal that was just started: choose it (machine key, pane key) as soon as the world shows it.
    pending_select: Option<(String, String)>,
    /// Set when the chosen pane was closed and nothing took its place (its workspace went with it): the terminal column
    /// stays blank, and the new worlds do not choose a pane by themselves, until the person chooses one. Cleared as soon
    /// as a pane is chosen again.
    left_blank: bool,
    /// Give the chosen terminal the keyboard focus at the next frame (a hidden view lost it).
    focus_pending: bool,
    /// The keyboard goes to the pop window at the next frame (set when the window was opened by an answer that came
    /// without a window to focus, see [`float_area`]).
    pop_focus_pending: bool,
    /// Splits the person asked for whose new pane the core has not listed yet (see `terminal_area`).
    pending_splits: Vec<PendingSplit>,
    /// A divider drag changed a layout that is not written yet; the frame writes it when the drag is over.
    divider_dirty: bool,
    /// The pane whose "swap places" button was pressed: while it is set every pane of the tab waits for a click, the
    /// next one swaps places with this pane and a click anywhere else only ends the wait (see `terminal_area`).
    swapping: Option<String>,
    /// The picture that was clicked in a terminal, shown big over the window until a click or Esc closes it (see
    /// `preview_area`).
    preview: Option<Preview>,
    /// The keyboard focus of the preview: it takes the keyboard while it is open, so Esc is its own.
    preview_focus: FocusHandle,
    /// The preview was just opened: give it the keyboard at the next frame.
    preview_focus_pending: bool,
    /// Pictures of closed previews that the window still has to drop from its atlas (done at the next frame).
    preview_gone: Vec<Arc<RenderImage>>,
    /// The size of the window at the last frame (a preview is sized from it when it opens).
    viewport: Size<Pixels>,
    /// The "add a machine" panel while it is open.
    add: Option<Entity<AddPanel>>,
    /// The floating terminal, when there is one: a lifted pane or a quick command's terminal (see `float_area`).
    float: Option<Float>,
    /// The quick terminals that are hidden (by their Hide button, or because another window took the place): each one
    /// stays alive and attached, only its window is not drawn, and the quick button that made it shows it again. Any
    /// number may be hidden at once; at most one window is on the screen, in `float` (see `float_area`).
    hidden: Vec<Float>,
    /// The dialog that edits the quick commands while it is open (see `float_area`).
    quick_panel: Option<Entity<QuickPanel>>,
    /// A problem to show over the terminal column (a failed call or a lost connection); empty while fine.
    status: String,
    /// The person's saved choices (the window is the one place that changes them).
    settings: Settings,
    /// Where the settings are kept; `None` means they cannot be saved.
    config_dir: Option<std::path::PathBuf>,
    /// The themes to choose from.
    catalog: Catalog,
    /// A sentence about the settings file for the settings panel.
    notice: Option<Notice>,
    /// Whether `workspace.json` was unreadable at the start (the settings panel says so).
    store_broken: bool,
    /// Dogr's own names, order and splits; written to `workspace.json` after a change.
    store: Store,
    /// What the window opens on: keeps the chosen pane for the next start and brings the last one back (see
    /// `choice.rs` and `ui/choice_area.rs`).
    choices: ChoiceMemory,
    /// The pane whose cards were last told that it was chosen (see `ui/choice_area.rs`, `note_last_pane`).
    last_pane_seen: Option<String>,
    /// The name field of the rename page while it is open.
    rename_input: Option<Entity<InputState>>,
    /// The change-folder page of a workspace while it is open (see `ui/folder_area.rs`).
    folder_form: Option<folder_area::FolderForm>,
    /// The remove page of a workspace while it is open: the box "Also delete the git worktree" and the run of git (see
    /// `ui/remove_area.rs`).
    removal: remove_area::RemovalForm,
    /// The page of a worktree card whose folder was deleted outside Dogr (what the restore is doing).
    restoring: missing_area::RestoreForm,
    /// The page that stands where the terminal would be while there is no usable herdr-core (see `ui/setup_area.rs`).
    setup: Option<setup_area::SetupPage>,
    /// The folders the core gave to the workspaces that have a folder of the person's own (key: machine key and space id),
    /// so that going back to the core's folder is possible. Rebuilt with every world.
    core_folders: HashMap<(String, String), String>,
    /// The workspaces (machine key and space id) whose card the person is removing: every terminal of the card is being
    /// ended, and the card must go with them instead of being kept empty (see `ui/hollow_area.rs`). An entry is dropped
    /// once the space has left the world.
    leaving: HashSet<(String, String)>,
    /// The mark picked on the rename page while it is open (`None` is the automatic mark); the Save button keeps it.
    rename_emoji: Option<&'static str>,
    /// The settings panel while it is open.
    settings_panel: Option<Entity<SettingsPanel>>,
    /// The small pop window of a machine card while it is open (its details, or why it is offline).
    info_pop: Option<InfoPop>,
    /// The element the open pop window belongs to (window coordinates); its arrow points at the middle of it.
    pop_anchor: Bounds<Pixels>,
    /// The focus of the pop window: the keyboard goes here when it opens, and Esc closes it while the focus is inside.
    pop_focus: FocusHandle,
    /// Where the elements a pop window can point at were last drawn, by key (see [`DogrApp::track`]). A click handler
    /// cannot ask its element for its bounds, so the elements note them here while they are painted.
    anchors: Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
    /// Which agent panes finished while nobody looked (the "ready" level of the dots and the urgency list).
    unseen: Unseen,
    /// Which spaces have a commander, read from the newest documents (see `commander`).
    commanders: Commanders,
    /// The git facts of the folders on screen, by machine (refreshed by `_git_timer`).
    git: GitBook,
    /// Which worktree folders were found deleted (asked of the machine, see `missing`).
    gone: GoneBook,
    /// Which coding agents each machine has (asked when a workspace's "add" menu opens, kept for a minute).
    agents: AgentBook,
    /// The inputs and the state of the "new workspace" page and the "add to workspace" menu while one is open.
    new_form: Option<NewForm>,
    /// The home folder of each machine (by machine key), asked once when a typed folder starts with `~` (see
    /// `ui/folder_area.rs`, `with_home`). An SSH machine has its own home, so it is a fact of the machine.
    homes: HashMap<String, String>,
    /// The fields of the dialog that makes or edits a machine group while one is open (see `ui/groups_area.rs`).
    group_form: Option<groups_area::GroupForm>,
    /// Where the card that is being dragged would land (the neighbour and the side); `None` when nothing is carried.
    reorder_over: Option<Over>,
    /// Keeps the timer that refreshes the git facts alive.
    _git_timer: Option<Task<()>>,
    /// What the notification rules remember about each agent pane (see `ui/notify_area.rs`).
    tracker: crate::notify::Tracker,
    /// Whether the window is currently the one in front (updated on activation events and on each frame). Both
    /// local notifications and unseen-finish tracking treat the shown panes as looked at only while this is `true`.
    window_active: bool,
    /// The origin of the clock the notification rules count on (they only need a clock that goes forward).
    clock: std::time::Instant,
    /// Keeps the once-a-second look of the notifications alive.
    _notify_timer: Option<Task<()>>,
    /// Keeps the watch on the window coming to the front alive (see `watch_foreground` in `ui/rex_area.rs`).
    _foreground: Option<Subscription>,
    /// The timer that redraws the window while a working status dot is on show (see `start_blink_timer`).
    _blink_timer: Option<Task<()>>,
    /// The timer that draws the window every 30 s so that the times of the pane rows move on (see `start_age_timer`).
    _age_timer: Option<Task<()>>,
    /// What the app knows about a newer Dogr (`ui/app_update_area.rs`); `None` on a system that has no update file.
    app_update: Option<crate::app_update::Status>,
    /// What the install of a newer Dogr is doing (`ui/app_update_area.rs`); `None` until the person starts one.
    app_install: Option<crate::app_install::Install>,
    /// Whether this copy can replace itself (it runs from an app folder); found once at the start.
    can_install: bool,
    /// The version whose reminder in the window's bottom right corner the person closed (in memory only: the reminder
    /// comes back at the next start while the version is still newer).
    update_dismissed: Option<String>,
    /// Monotonic counter incremented for each update check so switching channels discards stale in-flight results.
    update_generation: u64,
    /// Whether the person closed the reminder about a herdr-core that could not be updated at the start (or opened the
    /// settings from it). In memory only: it comes back at the next start while the core is still older
    /// (`ui/core_update_area.rs`, `core_toast`).
    core_toast_dismissed: bool,
    /// Whether the person closed the reminder about a dogr-backend core that is older than tested. In memory only: it comes
    /// back at the next start while the core is still older (`ui/core_update_area.rs`, `backend_toast`).
    backend_toast_dismissed: bool,
    /// The latest report of each open connection that announces the questions macOS asks for its program (a dogr-backend
    /// run from its Mac app; `ui/access_area.rs`). A connection that closes loses its report.
    access_reports: HashMap<ConnectionId, FolderAccess>,
    /// The questions whose reminder the person closed. In memory only; a question that comes later has a later time, so it
    /// is a new key and shows the reminder again (`access_toast::plan`).
    access_dismissed: HashSet<crate::access_toast::Key>,
    /// The connections whose report is being asked for right now: one ask per connection at a time.
    access_asking: HashSet<ConnectionId>,
    /// The timer that asks for those reports (see `start_access_timer`).
    _access_timer: Option<Task<()>>,
    /// The timer of the automatic look for a newer Dogr (see `start_update_timer`).
    _update_timer: Option<Task<()>>,
    /// The workspaces list shows only what needs the person (the header's bell switch). In memory only.
    only_needs: bool,
    /// The order of the urgency list while the pointer rests over it (the list holds still so a row does not move under a
    /// click); empty when no order is held.
    held: RefCell<Vec<String>>,
    /// Whether the pointer is over the urgency list (set while drawing, read by the next draw).
    list_hover: Rc<Cell<bool>>,
    /// What the pointer is on among the cards and pane rows of the compact tree (the names of `workspaces::card_hover_key`
    /// and `workspaces::row_hover_key`); the thing that is drawn from it is the branch bar (`bar`). A set, so the order in
    /// which the pointer leaves one thing and enters the next does not matter.
    hovered: HashSet<String>,
    /// The branch bar to draw in this frame: while the cards and rows are drawn each hovered one offers its bar
    /// (`DogrApp::offer_bar`) and the most exact one is kept; `branch_bar` draws it at the end of the frame, and the next
    /// frame starts with none.
    bar: RefCell<Option<workspaces::Bar>>,
    /// The button the pointer rests on and whose hint waits or shows (see `ui/hover_area.rs`).
    hover: Option<HoverState>,
    /// The wait before the hint shows; dropping it cancels the wait.
    hover_task: Option<Task<()>>,
    /// The pane (its address) that shows a short note at the bottom of its screen, and the key of the note's text:
    /// "Copied" after a copy, or the news of a paste of files (see `ui/terminal_area.rs`, `show_note`).
    note: Option<(String, &'static str)>,
    /// The wait before the note goes away; dropping it cancels the wait, so a newer note starts a full turn.
    note_task: Option<Task<()>>,
    /// The panes whose terminal the core keeps at another size than this window's grid, and for how long
    /// (see `size_note.rs`): another window was active last and set the size. Filled once per frame.
    size_notes: SizeNotes,
    /// The words typed on the find page for each pane, kept while the page is closed, by pane address.
    find_words: HashMap<String, String>,
    /// The panes whose find words are searched as a regular expression (the switch of the find page), by pane address;
    /// kept while the page is closed. A pane whose backend cannot search for a pattern ignores it.
    find_regex: HashSet<String>,
    /// The commands used lately on the commands page of the search panel, newest first (kept until the app closes).
    recent_commands: Vec<crate::commands::Command>,
    /// The search panel while it is open (see `ui/search_area.rs`).
    search: Option<search_area::SearchPanel>,
    /// The clipboard panel while it is open (see `ui/clipboard_area.rs`).
    clip: Option<clipboard_area::ClipOpen>,
    /// Whether the clipboard panel should regain keyboard focus on the next frame (set when a picture preview opened
    /// from the clipboard closes, so clicking behind the modeless clipboard still focuses the terminal instead).
    clip_focus_pending: bool,
    /// The open conversation panels, by pane address (see `ui/conversation_area.rs`).
    conversations: HashMap<String, conversation_area::ConversationOpen>,
    /// Where the closed panel of a pane was scrolled to, by pane address; none while it stood at the newest rows.
    conversation_places: HashMap<String, crate::conversation_panel::Place>,
    /// Whether the edge of a conversation panel was dragged and its width has not been saved yet.
    conversation_dragged: bool,
    /// The pane that asked for the find page and has not got it yet (opened at the next frame, which has a window).
    find_pending: Option<String>,
    /// When the next look at `size_notes` is due and the wait that makes it: a difference shows its note only after
    /// it has lasted a while, and nothing else would draw the window then. Dropping it cancels the wait.
    size_wake: Option<(std::time::Instant, Task<()>)>,
    /// The window's size in the last frame it was in its normal state (not maximised, not full screen); `None` before the
    /// first frame. A different size is a resize to remember (see `ui/chrome_area.rs`).
    window_seen: Option<crate::settings::WindowSize>,
    /// The short wait before a resized window's size is written to the settings file; a newer size replaces (and so
    /// cancels) it.
    window_save: Option<Task<()>>,
    /// The first column that is drawn, which carries the window buttons (see `ui/chrome_area.rs`); set every frame.
    first_column: layout::First,
    /// The room the window buttons take from the left edge of the first column, in logical pixels (0 off macOS and in
    /// full screen); set every frame.
    lights: f32,
    /// Where a press on an empty part of the top edge started: the window follows once the pointer has moved a little.
    drag_from: Option<Point<Pixels>>,
}

/// The machine a terminal is started on.
///
/// # Parameters
/// - `world`: the machines the window knows.
/// - `key`: the machine's key; empty means the computer the window runs on.
///
/// # Returns
/// The machine's id, or `None` when no such machine is known (it was removed meanwhile).
// TEST:ui::tests[a_launch_without_a_machine_goes_to_this_computer, a_launch_on_a_machine_that_is_gone_finds_nothing]
fn launch_target(world: &World, key: &str) -> Option<ScopedMachineId> {
    if key.is_empty() {
        // The cores of this computer can each be off: a connected herdr-core first, then any connected core of this
        // computer, then whatever is there (the start then fails with the machine's own words).
        let here = || world.machines.iter().filter(|m| m.is_on_this_computer());
        return here()
            .find(|m| m.is_this_computer() && m.connected())
            .or_else(|| here().find(|m| m.connected()))
            .or_else(|| here().next())
            .map(|m| m.id.clone());
    }
    world.machine(key).map(|m| m.id.clone())
}

/// Whether a terminal started on a machine is for ANOTHER machine than the one the window runs on.
///
/// A key says nothing about it: every machine's key names its connection and machine (the computer's own key is not
/// empty), so the answer comes from the machine itself. It decides the shell to start ([`session::shell_argv`]: another
/// machine knows its own shell) and whether the quick commands use the window's own OS ([`DogrApp::run_quick`]).
///
/// # Parameters
/// - `world`: the machines the window knows.
/// - `key`: the machine's key; empty means the computer the window runs on.
///
/// # Returns
/// `false` for this computer; `true` for any other machine, and also for one that is not known (nothing is started on
/// it, and a launch must not assume its shell).
// TEST:ui::tests[a_launch_is_remote_unless_it_is_for_this_computer]
fn launch_is_remote(world: &World, key: &str) -> bool {
    !(key.is_empty() || world.machine(key).is_some_and(|m| m.is_this_computer()))
}

/// Whether a launch targets this computer itself (an empty key, a herdr-core host, or a dogr-backend host), so local
/// tools like `dgrs` belong on its `PATH`.
///
/// # Parameters
/// - `world`: the machines the window knows.
/// - `key`: the machine's key, or empty for this computer.
// TEST:ui::tests[a_core_terminal_launches_on_its_own_host_machine]
fn launch_is_on_this_computer(world: &World, key: &str) -> bool {
    key.is_empty()
        || world
            .machine(key)
            .is_some_and(MachineView::is_on_this_computer)
}

/// Finds the machine key of a local core's own host machine, so a terminal launched for that core opens on its own
/// card instead of jumping to another core on this computer.
///
/// # Parameters
/// - `world`: the machines the window knows.
/// - `through`: the core record's id (`DgrnHost::id`).
///
/// # Returns
/// The host machine's key when present and connected, else empty (so [`launch_target`] falls back to any local core).
// TEST:ui::tests[a_core_terminal_launches_on_its_own_host_machine]
fn core_host_key(world: &World, through: &str) -> String {
    let connection = dgrn_hosts::connection_of(through);
    world
        .machines
        .iter()
        .find(|m| m.id.connection == connection && m.is_on_this_computer() && m.connected())
        .map(MachineView::key)
        .unwrap_or_default()
}

/// What to start in a new terminal ([`DogrApp::launch_terminal`]).
struct Launch {
    /// The machine's key (empty for the one the core runs on).
    machine: String,
    /// The program and its arguments; empty means the machine's own shell.
    argv: Vec<String>,
    /// The folder to start in; `None`: the machine's home.
    cwd: Option<String>,
    /// The labels that put the terminal in a space and a tab ([`session::labels_in`]).
    labels: Vec<(String, String)>,
}

/// What to do with a hidden background core after removing its last remote machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HiddenCoreAfter {
    /// Drop Dogr's hidden record so it stops auto-reconnecting, while leaving the daemon running.
    KeepDaemon,
    /// Drop Dogr's hidden record and run `<program> server stop` for that core's session.
    StopDaemon,
}

/// The small pop windows that belong to a machine card.
#[derive(Clone, Debug, PartialEq, Eq)]
enum InfoPop {
    /// The details of a machine. `removing` is true while the page asks "Remove this machine?".
    Details {
        /// The machine's key (see [`machine_key`]).
        key: String,
        /// Whether the page shows the question before the machine is removed.
        removing: bool,
    },
    /// Why a machine cannot be reached (the red question mark on its card).
    Why {
        /// The machine's key (see [`machine_key`]).
        key: String,
    },
    /// The page that renames a machine (a local alias, see [`crate::store`]); the field is [`DogrApp::rename_input`].
    Rename {
        /// The machine's key (see [`machine_key`]).
        key: String,
    },
    /// The small window of a workspace card (details, rename, close), see [`spaces_area`].
    Space {
        /// The machine's key (see [`machine_key`]).
        machine: String,
        /// The space's id.
        space: String,
        /// The page that is shown.
        page: Page,
    },
    /// The small window of a pane row (details, rename, close), see [`spaces_area`].
    Pane {
        /// The pane's address.
        address: String,
        /// The page that is shown.
        page: Page,
    },
    /// The menu a right click on a pane opens: swap, float, split right, split down and close, see [`terminal_area`].
    PaneMenu {
        /// The pane's address.
        address: String,
    },
    /// The page of the workspaces header's plus: a new workspace in a folder, see [`new_area`].
    NewSpace {
        /// The machine's key (see [`machine_key`]).
        machine: String,
    },
    /// The menu of a workspace card's plus: a terminal, an agent or a worktree for this workspace, see [`new_area`].
    Menu {
        /// The machine's key (see [`machine_key`]).
        machine: String,
        /// The space's id.
        space: String,
        /// The page that is shown.
        page: MenuPage,
    },
    /// The details of a machine group (name, members, edit and delete), see [`groups_area`].
    Group {
        /// The group's id.
        id: String,
    },
    /// The dialog that makes a group or edits one; its fields are [`DogrApp::group_form`], see [`groups_area`].
    GroupEdit,
    /// The small window under the plus of a merged list that asks which machine gets the new workspace, see
    /// [`groups_area`].
    GroupMachine,
    /// The question before a group is deleted, see [`groups_area`].
    GroupDelete {
        /// The group's id.
        id: String,
    },
    /// The question that a quick command's program is not on the machine: install it in a floating terminal? See
    /// [`float_area`].
    QuickInstall {
        /// The quick command's place in the settings list.
        index: usize,
        /// The key of the machine the program was not found on (see [`machine_key`]).
        machine: String,
    },
}

/// Whether a small pop window is a dialog in the middle of the window (see [`DogrApp::pop_centered`] for the rule).
///
/// # Parameters
/// - `pop`: the open small window, or `None`.
///
/// # Returns
/// `true` for a form or a "remove it?" question, `false` for everything that keeps its arrow (and for no window).
// TEST:ui[pop_windows_are_centred_by_what_they_ask]
fn info_pop_is_centered(pop: Option<&InfoPop>) -> bool {
    match pop {
        Some(
            InfoPop::NewSpace { .. }
            | InfoPop::GroupEdit
            | InfoPop::GroupDelete { .. }
            | InfoPop::QuickInstall { .. },
        ) => true,
        Some(InfoPop::Menu { page, .. }) => *page != MenuPage::Start,
        Some(InfoPop::Details { removing, .. }) => *removing,
        // Only a space still asks before it is removed; a pane is closed at once.
        // The folder page is a form like the "new workspace" page.
        Some(InfoPop::Space { page, .. }) => {
            matches!(page, Page::Remove | Page::Folder | Page::Missing)
        }
        Some(
            InfoPop::Why { .. }
            | InfoPop::Rename { .. }
            | InfoPop::PaneMenu { .. }
            | InfoPop::Pane { .. }
            | InfoPop::Group { .. }
            | InfoPop::GroupMachine,
        )
        | None => false,
    }
}

/// Whether the add panel opens by itself at the start.
///
/// # Parameters
/// - `cores`: how many cores the window lists (the one a run is tied to included).
/// - `rex_servers`: how many Rex servers the person kept.
///
/// # Returns
/// `true` only when there is neither a core nor a server: the window would show nothing else.
// TEST:ui[the_add_panel_opens_by_itself_only_when_there_is_nothing_to_show]
fn add_opens_by_itself(cores: usize, rex_servers: usize) -> bool {
    cores == 0 && rex_servers == 0
}

impl DogrApp {
    /// Builds the window's content.
    ///
    /// # Parameters
    /// - `startup`: the settings, the theme list and the theme in use, and the core a test run is tied to.
    /// - `cx`: the view context.
    pub fn new(startup: Startup, cx: &mut Context<Self>) -> Self {
        let palette = Palette::new(&startup.tokens);
        let terminal_theme = palette::terminal_theme(&startup.tokens);
        // A run tied to a scratch core runs its terminals the way a scratch core needs (see `session::shell_argv`).
        let scratch = startup
            .fixed
            .as_ref()
            .is_some_and(|fixed| fixed.scratch.is_some());
        let mut app = DogrApp {
            model: Model::default(),
            palette,
            terminal_theme,
            side_widths: layout::Wanted::at(startup.settings.ui_factor()),
            column_px: (layout::MACHINES_RANGE.0, layout::SPACES_RANGE.0),
            folded: startup.settings.folded,
            corner_pointer: None,
            handles: backend::Handles::new(),
            documents: no_documents(),
            layout_writes: HashSet::new(),
            _layout_retry: None,
            seen_writes: HashSet::new(),
            seen_flushed_at: None,
            scratch,
            fixed: startup.fixed,
            backends: crate::backends::BackendsState::default(),
            dgrm: crate::dgrm_tool::DgrmState::default(),
            core_update: session::CoreUpdate::default(),
            backend_update: session::CoreUpdate::default(),
            rex: rex_area::RexState::new(),
            rex_edit: rex_edit_area::RexEdit::default(),
            dgrn: dgrn_area::DgrnState::new(),
            pending_core_add: None,
            temp_hidden_core: None,
            panes: HashMap::new(),
            attaching: HashSet::new(),
            made_here: HashSet::new(),
            pending_select: None,
            left_blank: false,
            focus_pending: true,
            pop_focus_pending: false,
            pending_splits: Vec::new(),
            divider_dirty: false,
            swapping: None,
            preview: None,
            preview_focus: cx.focus_handle(),
            preview_focus_pending: false,
            preview_gone: Vec::new(),
            viewport: Size::default(),
            add: None,
            float: None,
            hidden: Vec::new(),
            quick_panel: None,
            status: String::new(),
            settings: startup.settings,
            config_dir: startup.config_dir,
            catalog: startup.catalog,
            notice: startup.settings_broken.then_some(Notice::Broken),
            store_broken: startup.store_broken,
            // Before `store` is moved: the choice that was kept the last time.
            choices: ChoiceMemory::new(startup.store.choice().cloned(), std::time::Instant::now()),
            last_pane_seen: None,
            store: startup.store,
            rename_input: None,
            folder_form: None,
            removal: remove_area::RemovalForm::default(),
            restoring: missing_area::RestoreForm::default(),
            setup: None,
            core_folders: HashMap::new(),
            leaving: HashSet::new(),
            rename_emoji: None,
            settings_panel: None,
            pop_anchor: Bounds::default(),
            info_pop: None,
            pop_focus: cx.focus_handle(),
            anchors: Rc::new(RefCell::new(HashMap::new())),
            unseen: Unseen::new(),
            commanders: Commanders::default(),
            git: GitBook::new(),
            gone: GoneBook::new(),
            agents: AgentBook::new(),
            new_form: None,
            homes: HashMap::new(),
            group_form: None,
            reorder_over: None,
            _git_timer: None,
            tracker: crate::notify::Tracker::new(),
            window_active: false,
            clock: std::time::Instant::now(),
            _notify_timer: None,
            _foreground: None,
            _blink_timer: None,
            _age_timer: None,
            app_update: crate::app_update::target_name().map(|_| crate::app_update::Status::Idle),
            app_install: None,
            // In-place updates apply to macOS `.app` bundles, installed Windows `Dogr.exe` copies, and installed/portable
            // Linux `dogr-app` binaries; `cargo run` dev builds open the release page.
            can_install: Self::running_install().is_some(),
            update_dismissed: None,
            update_generation: 0,
            core_toast_dismissed: false,
            backend_toast_dismissed: false,
            access_reports: HashMap::new(),
            access_dismissed: HashSet::new(),
            access_asking: HashSet::new(),
            _access_timer: None,
            _update_timer: None,
            only_needs: false,
            held: RefCell::new(Vec::new()),
            list_hover: Rc::new(Cell::new(false)),
            hovered: HashSet::new(),
            bar: RefCell::new(None),
            hover: None,
            hover_task: None,
            note: None,
            note_task: None,
            size_notes: SizeNotes::default(),
            find_words: HashMap::new(),
            find_regex: HashSet::new(),
            recent_commands: Vec::new(),
            search: None,
            clip: None,
            clip_focus_pending: false,
            conversations: HashMap::new(),
            conversation_places: HashMap::new(),
            conversation_dragged: false,
            find_pending: None,
            size_wake: None,
            window_seen: None,
            window_save: None,
            first_column: layout::First::Machines,
            lights: 0.0,
            drag_from: None,
        };
        // A quick terminal is ended when the app quits (nothing could show it any more).
        Self::end_float_on_quit(cx);
        // Before `start_dgrn`, whose quit hook closes the connections the last write needs.
        Self::flush_seen_on_quit(cx);
        // A click on a system notification brings the app to the front on its pane.
        Self::listen_to_notifications(cx);
        // Every core is a link of its own (`ui/dgrn_area.rs`): the first frame already has its cards, as connecting, and the
        // store reads the documents of every connection against the machines of every connection.
        let with_cores = app.with_dgrn(empty_world());
        // The old file's machine names become the machines of this world before anything is read by key.
        app.resolve_old_names(&with_cores);
        let documents = app.all_documents().into_owned();
        app.store
            .receive_layouts(&with_cores, &documents, store::now_secs());
        app.commanders.receive(&documents);
        // The folders the person gave to workspaces are laid over the first world, as over every later one.
        let first = app.with_hollow(with_cores);
        let first = app.with_folders(first);
        // The servers of the Rex list are shown from the first frame, as connecting.
        let first = app.with_rex(first);
        app.model = Model::new(first);
        app.model.select_first_pane();
        // The pane that was chosen when the window was closed comes back (when it is there already).
        app.settle_choice(cx);
        app.ensure_attached(cx);
        app.start_git_timer(cx);
        app.start_notify_timer(cx);
        app.flush_shared_layout(cx);
        // The marks of the agents start from what the other windows recorded: what finished while this window was
        // closed is news, what a window already showed is not.
        app.take_in_seen();
        let looking =
            crate::unseen::looking(app.window_active, app.model.selection.pane.as_deref());
        app.unseen.update(&app.model.world.machines, looking);
        app.flush_seen(cx);
        app.start_layout_retry(cx);
        app.start_blink_timer(cx);
        app.start_age_timer(cx);
        app.start_rex(cx);
        app.start_dgrn(cx);
        // The look for a newer Dogr needs no core: it runs while every core is still connecting or lost.
        app.start_update_timer(cx);
        // The look for folder questions asks only the connections that exist at the moment, so it needs no core either:
        // with none open (or none that announces the report) every round does nothing.
        app.start_access_timer(cx);
        app
    }

    /// Shows a problem over the terminal column.
    ///
    /// # Parameters
    /// - `text`: what happened (data from the connection or a translated text).
    /// - `cx`: the view context (asks for a redraw).
    pub fn set_status(&mut self, text: String, cx: &mut Context<Self>) {
        self.status = text;
        cx.notify();
    }

    /// Turns the names of the old file format into the machines of a world (format 1 named machines by text).
    ///
    /// Run it with every world, the first one included, before anything is read or written under the keys of the
    /// world. A machine that is not in the world yet stays marked and is tried again with the next one (see
    /// `store/legacy.rs`). The remembered choice moves with the names, so the memory that still waits for it takes
    /// the new keys too.
    ///
    /// # Parameters
    /// - `world`: the newest world.
    // TEST:store::legacy::tests[a_marked_machine_moves_to_the_machine_of_the_world_with_everything_it_kept]
    fn resolve_old_names(&mut self, world: &World) {
        if self
            .store
            .resolve_legacy(&store::legacy::resolver(&world.machines))
        {
            self.choices.rekey(self.store.choice());
            self.flush_store();
        }
    }

    /// Lays the world out again from what every link knows now: keeps the choice while it exists, lets go of terminals
    /// whose pane is gone, attaches the chosen pane. It is called whenever a core or a Rex server tells something new.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    fn apply_world(&mut self, cx: &mut Context<Self>) {
        // The machines of the cores come first, and the layouts are read from the documents of every connection (see
        // `ui/dgrn_area.rs`): a document whose machine is missing here would be forgotten.
        let world = self.with_dgrn(empty_world());
        self.resolve_old_names(&world);
        let documents = self.all_documents().into_owned();
        self.store
            .receive_layouts(&world, &documents, store::now_secs());
        self.commanders.receive(&documents);
        // A main card that holds only worktrees has no terminal, so the core does not list it: it is put back first,
        // while the old world is still there to say what held worktrees (see `ui/hollow_area.rs`).
        let world = self.with_hollow(world);
        // The folders the person gave to workspaces replace the core's (see `ui/folder_area.rs`).
        let world = self.with_folders(world);
        // The machines of the Rex servers follow the core's (see `ui/rex_area.rs`).
        let world = self.with_rex(world);
        // The folders of workspaces that left are kept for the "new workspace" page, while the old world is still there
        // to say what left (see `note_closed` in `ui/new_area.rs`).
        self.note_closed(&world);
        // A choice made since the last world is the person's: keep it before the world changes anything.
        self.note_choice();
        self.note_last_pane();
        // A chosen pane again (the person chose one, or a terminal that was just started): the blank state is over.
        if self.model.selection.pane.is_some() {
            self.left_blank = false;
        }
        // The chosen pane, its machine, and the panes of its tab group before the change: when the pane is closed, the
        // next pane is picked from where it was (see below) instead of jumping to the first pane of the machine.
        let before = self.model.selection.pane.clone().map(|gone| {
            let order: Vec<String> = self
                .model
                .selected_tab()
                .map(|t| t.panes.iter().map(PaneView::key).collect())
                .unwrap_or_default();
            (gone, self.model.selection.machine.clone(), order)
        });
        self.model.apply(world);
        if let Some((gone, machine, order)) = before
            && self.model.selection.pane.is_none()
            && self.model.selection.machine == machine
            && self.model.selected_machine().is_some_and(|m| m.connected())
        {
            // The pane is gone and its machine still answers: it was closed (a machine that dropped out is not this).
            // The next pane is the first of its tab group, else the first of its workspace, and when the workspace
            // went with it nothing is chosen and the terminal column stays blank.
            let keys = self.model.pane_keys();
            let alive: HashSet<&str> = keys.iter().map(String::as_str).collect();
            let next = workspaces::after_close(
                &order,
                &gone,
                &alive,
                self.model.selected_space(),
                &self.store,
                machine.as_deref().unwrap_or_default(),
            );
            match next {
                Some(next) => {
                    self.model.select_pane(&next);
                    self.focus_pending = true;
                }
                None => self.left_blank = true,
            }
        }
        // Dogr's own entries follow what exists now (colours for new spaces, `seen` times); written only on a change.
        let now = store::now_secs();
        for machine in &self.model.world.machines {
            self.store.sync(machine, now);
        }
        // The split layouts follow the panes (a closed pane leaves its tree, a pane made elsewhere joins it).
        self.settle_splits();
        self.flush_shared_layout(cx);
        self.refresh_git(cx);
        self.refresh_gone(cx);
        self.resolve_pending(cx);
        // The floating terminal follows the world (a lifted pane that is gone, a quick terminal that ended).
        self.settle_float(cx);
        // With no pane chosen (the first world, or a machine that was just chosen) the window shows a terminal at once;
        // after a close that took the workspace with it the person decides what comes next.
        if !self.left_blank {
            self.model.select_first_pane();
        }
        // The pane of the last time comes back as soon as its machine is there; what the app picked is kept.
        self.settle_choice(cx);
        // Which agent panes finished while nobody looked (the chosen pane counts as looked at only while this window
        // is in front), and what the other windows looked at (their records come with the documents, which
        // `Update::Documents` brings through here too). This comes after the choice has settled, so the pane that is
        // about to be on the screen is already the chosen one and is not marked when in front, nor is a record of the
        // previous choice left in the document.
        self.take_in_seen();
        let looking =
            crate::unseen::looking(self.window_active, self.model.selection.pane.as_deref());
        self.unseen.update(&self.model.world.machines, looking);
        self.flush_seen(cx);
        let alive: HashSet<String> = self.model.pane_keys().into_iter().collect();
        // A quick terminal is in no space, so the world's pane list does not hold it: its screen stays while it floats.
        let floating: Vec<String> = self
            .float
            .iter()
            .chain(self.hidden.iter())
            .map(|f| f.address.clone())
            .collect();
        self.panes
            .retain(|address, _| alive.contains(address) || floating.contains(address));
        // Also here, not only when a frame is drawn: the panel of a pane that is gone must stop reading its session even
        // while the window is not being drawn.
        self.sync_conversations(cx);
        self.ensure_attached(cx);
        cx.notify();
    }

    /// Chooses the terminal that was just started once the world shows it.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    fn resolve_pending(&mut self, cx: &mut Context<Self>) {
        let Some((machine, pane)) = self.pending_select.clone() else {
            return;
        };
        let present = self
            .model
            .machine(&machine)
            .is_some_and(|m| m.panes().any(|p| p.key_is(&pane)));
        if !present {
            return;
        }
        self.pending_select = None;
        self.model.reach_machine(&machine);
        self.model.select_pane(&pane);
        self.focus_pending = true;
        self.status.clear();
        self.ensure_attached(cx);
        cx.notify();
    }

    /// Attaches the terminals of the shown tab group that are not attached yet: every pane that is drawn needs its
    /// screen. The call waits on the core, so it runs on the background executor; the view is built when the answer is
    /// back.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    fn ensure_attached(&mut self, cx: &mut Context<Self>) {
        // No connection is open yet: the next world, after one is, asks again.
        if self.handles.is_empty() {
            return;
        }
        let mut wanted = self.shown_panes();
        // The floating window needs its screen too (a quick terminal is in no tab).
        let shown = self.shown();
        let tab_floats = self
            .float
            .iter()
            .chain(self.hidden.iter())
            .filter(|f| {
                shown
                    .as_ref()
                    .is_some_and(|s| f.machine == s.machine && f.tab == s.key)
            })
            .filter(|f| !f.address.is_empty())
            .map(|f| f.address.clone())
            .collect::<Vec<_>>();
        for key in tab_floats {
            if !wanted.contains(&key) {
                wanted.push(key);
            }
        }
        for key in wanted {
            if self.panes.contains_key(&key) || !self.attaching.insert(key.clone()) {
                continue;
            }
            // The terminal is read off its key, not off the world: a quick terminal that was just started is attached
            // before the world lists it.
            let Some(pane) = identity::parse_pane_key(&key) else {
                self.attaching.remove(&key);
                continue;
            };
            // The pane's own connection and its address on that backend, the same way for every backend. Without them (the
            // connection is not open now, or a Rex block no window shows) the next world asks again.
            let Some((handle, terminal)) = self.handles.terminal(&self.model.world, &pane) else {
                self.attaching.remove(&key);
                continue;
            };
            // A terminal of a machine reached through the core's own link takes a pasted file by `terminal.put` (the
            // sender is built only when the backend has that call, see `attached_io::open`).
            let remote = self
                .model
                .world
                .machine(&identity::machine_key(&pane.0.machine))
                .is_some_and(|m| m.origin == Origin::Proxied);
            // Asked for the size the backend already gives the terminal, so that it is not shrunk to the default and grown
            // again when the view measures its pane (see `session::start_grid`).
            let start = session::start_grid(self.core_grid(&key));
            let theme = &self.terminal_theme;
            let display = attached_io::colours(theme.fg, theme.bg, theme.cursor);
            cx.spawn(async move |this, cx| {
                // The call waits on the backend, so it runs on the background executor.
                let result = cx
                    .background_executor()
                    .spawn(
                        async move { attached_io::open(handle, terminal, start, remote, display) },
                    )
                    .await;
                let _ = this.update(cx, |app, cx| app.attached(key, result, start, cx));
            })
            .detach();
        }
    }

    /// The answer of an attach: builds the terminal view and starts feeding it.
    ///
    /// # Parameters
    /// - `key`: the pane's key.
    /// - `result`: what the attach brought (the attachment, the state a snapshot backend sent first, who owns the size and
    ///   the sender of pasted files), or why it failed.
    /// - `start`: the grid the attach asked for; the screen state starts with the same one.
    /// - `cx`: the view context.
    fn attached(
        &mut self,
        key: String,
        result: Result<Opened, String>,
        start: (u16, u16),
        cx: &mut Context<Self>,
    ) {
        self.attaching.remove(&key);
        let Opened {
            attachment,
            restore,
            explicit_size,
            upload,
            display,
        } = match result {
            Ok(opened) => opened,
            Err(why) => {
                self.set_status(format!("attach: {why}"), cx);
                return;
            }
        };
        // The pane went away while the call was running: dropping the attachment leaves the terminal again.
        if !self.model.pane_keys().contains(&key) && !self.is_float_address(&key) {
            return;
        }
        let handle = attachment.handle().clone();
        // One thread reads the attachment and hands its items to the reader task below; credit goes back to the backend only
        // when the view has fed its screen (`attached_io::AttachedIo::credit`), so the thread never runs ahead.
        let items = pump::forward(attachment);
        let (cols, rows) = start;
        // The screen state. A backend that replays output (herdr-core) starts blank and is filled by the replay; one that
        // sends its state first (Rex) starts from that snapshot (it has the server's size, and the view gives it the
        // window's at the first paint, as for any terminal).
        let mut vt = match restore {
            None => Vt::new(cols, rows),
            Some(restore) => match Vt::restore(&restore.bytes, &RestoreLimits::default()) {
                Ok(vt) => vt,
                Err(why) => {
                    // The attachment is dropped here, which leaves the terminal again.
                    self.set_status(format!("attach: {why}"), cx);
                    return;
                }
            },
        };
        // The way to the program: the same object for every backend; what differs is what the backend said at attach.
        let io: Rc<dyn TerminalIo> = Rc::new(AttachedIo::new(
            handle.clone(),
            explicit_size,
            upload,
            display,
        ));
        // The Mac default composes characters with Option; a shell user wants Alt (word jumps), so both Option keys send Alt.
        vt.option_as_alt = OptionAsAlt::Both;
        // Big pictures a program draws are kept on disk and libghostty holds a blank stand-in (dogr_term::pictures);
        // when the folder cannot be made the pictures simply stay in libghostty as before.
        let _ = vt.keep_pictures(dogr_term::pictures::Options::new(
            dogr_term::pictures::scratch_dir(),
        ));
        let font = GridFont {
            family: fonts::FAMILY,
            size: self.settings.font_size,
        };
        let theme = self.terminal_theme.clone();
        let view = cx.new(|cx| {
            let mut view = TerminalView::new(vt, io, font, PADDING, cx);
            view.ctrl_v_pastes = settings::HAS_CTRL_V_PASTE_SWITCH && self.settings.ctrl_v_pastes;
            view.set_theme(theme, cx);
            view
        });
        // A click on a picture the program drew: show it big over this pane. The pane's key names it.
        let pane = key.clone();
        let picture = cx.subscribe(&view, move |this, _, clicked: &PictureClicked, cx| {
            this.show_preview(&pane, clicked, cx);
        });
        // The terminal copied a selection: the pane shows "Copied" for a moment.
        let pane = key.clone();
        let copied = cx.subscribe(&view, move |this, _, _: &Copied, cx| {
            this.show_copied(&pane, cx);
        });
        // A copy of the backend's stored history that could not be done: the pane says why.
        let pane = key.clone();
        let copy_failed = cx.subscribe(&view, move |this, _, note: &CopyNote, cx| {
            this.show_copy_note(&pane, *note, cx);
        });
        // A paste of files or a picture: the pane tells that it is sending, or why something was not pasted.
        let pane = key.clone();
        let pasted = cx.subscribe(&view, move |this, _, note: &PasteNote, cx| {
            this.show_paste_note(&pane, *note, cx);
        });
        // The find shortcut: the find page opens at the next frame (it needs a window to take the keyboard).
        let pane = key.clone();
        let find_asked = cx.subscribe(&view, move |this, _, _: &FindRequested, cx| {
            this.ask_find(&pane, cx);
        });
        let pane = key.clone();
        let find_changed = cx.subscribe(&view, move |this, _, _: &FindChanged, cx| {
            this.find_news(&pane, cx);
        });
        let pane = key.clone();
        let focus_gained = cx.subscribe(&view, move |this, _, _: &FocusGained, cx| {
            this.focus_gained(&pane, cx);
        });
        let screen = view.downgrade();
        let reader_key = key.clone();
        let reader = cx.spawn(async move |app, cx| {
            // Whether the stream ended in a way that was told (an end item or the view gone).
            let mut told = false;
            while let Ok(pumped) = items.recv().await {
                let problem = match pumped {
                    Pumped::Item(StreamItem::Output(bytes)) => {
                        // The view is gone (the pane closed): nothing left to feed.
                        if screen.update(cx, |v, cx| v.feed(bytes, cx)).is_err() {
                            told = true;
                            break;
                        }
                        continue;
                    }
                    // Sizes, exits and failed inputs need nothing here: the end item follows an exit.
                    Pumped::Item(_) => continue,
                    Pumped::End { reason, note } => {
                        told = true;
                        match pump::problem_text(&reason, note.as_deref()) {
                            Some(problem) => problem,
                            // The window itself left the terminal: nobody needs to be told.
                            None => break,
                        }
                    }
                };
                let _ = app.update(cx, |app, cx| {
                    if let Some(pane) = app.panes.get_mut(&reader_key) {
                        pane.problem = Some(problem);
                    }
                    cx.notify();
                });
                break;
            }
            // The reader thread died without an end item: the connection is the likeliest thing that went wrong.
            if !told {
                let _ = app.update(cx, |app, cx| {
                    if let Some(pane) = app.panes.get_mut(&reader_key) {
                        pane.problem = Some("connection to the core lost".to_owned());
                    }
                    cx.notify();
                });
            }
        });
        self.panes.insert(
            key.clone(),
            PaneTerminal {
                view,
                _reader: reader,
                handle,
                problem: None,
                _picture: picture,
                _copied: copied,
                _copy_note: copy_failed,
                _paste: pasted,
                _find_asked: find_asked,
                _find_changed: find_changed,
                _focus_gained: focus_gained,
            },
        );
        if self.made_here.remove(&key) {
            self.made_here(&key, cx);
        }
        // A terminal attached anew (a lost connection came back) has no search yet: an open find page starts it again.
        self.find_again(&key, cx);
        self.focus_pending = true;
        cx.notify();
    }

    /// A terminal was made in this window (a new space, a split, a quick command): this window sets its size.
    ///
    /// Every window that shows the terminal's tab attaches it by itself, and the first of them gets the size of a new
    /// terminal; that may be a window nobody uses, on another computer. The window the person made it in takes the size as a
    /// click on its screen would: now when it is attached already, else at the end of the attach.
    ///
    /// # Parameters
    /// - `key`: the terminal's pane key.
    /// - `cx`: the view context.
    // TEST: none; checked with two windows (docs/design.md, "The size follows use, not focus")
    fn made_here(&mut self, key: &str, cx: &mut Context<Self>) {
        match self.panes.get(key) {
            Some(pane) => pane.view.update(cx, |view, _| view.take_size()),
            None => {
                self.made_here.insert(key.to_owned());
            }
        }
    }

    /// The view of the chosen pane's terminal, once it is attached.
    fn chosen_view(&self) -> Option<&Entity<TerminalView>> {
        // A floating window over the shown tab takes the keyboard (a hidden one does not).
        if let Some(float) = self.float_here()
            && !float.address.is_empty()
        {
            return self.panes.get(&float.address).map(|pane| &pane.view);
        }
        let address = self.model.selection.pane.as_ref()?;
        self.panes.get(address).map(|pane| &pane.view)
    }

    /// Starts a program in a new terminal (a new space with one tab) and chooses it when it shows up.
    ///
    /// # Parameters
    /// - `machine`: the machine's key (empty for the one the core runs on).
    /// - `argv`: the program; empty means the machine's own shell.
    /// - `cx`: the view context.
    fn start_terminal(&mut self, machine: String, argv: Vec<String>, cx: &mut Context<Self>) {
        let launch = Launch {
            machine,
            argv,
            cwd: None,
            labels: session::new_space_labels(),
        };
        // A failure of this plain start has no page to show it on: it goes to the status line.
        self.launch_terminal(launch, cx, |app, result, cx| {
            if let Err(why) = result {
                app.set_status(format!("new space: {why}"), cx);
            }
        });
    }

    /// Starts a terminal and chooses it when it shows up in the world; tells the caller how the start ended.
    ///
    /// # Parameters
    /// - `launch`: what to start and where.
    /// - `cx`: the view context.
    /// - `done`: called on the window's thread when the core has answered, with the new pane's key or the core's
    ///   words; the terminal is already on its way to be chosen when it runs.
    fn launch_terminal(
        &mut self,
        launch: Launch,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Result<String, String>, &mut Context<Self>) + 'static,
    ) {
        let Some(target) = launch_target(&self.model.world, &launch.machine) else {
            done(self, Err("the machine is not known".into()), cx);
            return;
        };
        let machine = identity::machine_key(&target);
        // The one handle of the machine's connection: the core and a Rex server are started the same way.
        let Some(handle) = self.handles.of_machine(&target) else {
            done(self, Err(t("desktop.rex.notConnected").to_string()), cx);
            return;
        };
        // `dgrs` is found in terminals of this computer only: another machine has no such folder.
        let path = launch_is_on_this_computer(&self.model.world, &launch.machine)
            .then(dgrs_tool::path_for_local_terminals)
            .flatten();
        // What the backend applies is asked of the handle, never read from the backend's name.
        let options = session::start_options(
            handle.start_support(),
            target.clone(),
            launch.argv,
            launch.cwd,
            launch.labels,
            path,
        );
        let start = move || {
            handle
                .run(&options, CallOptions::default())
                .map_err(|e| format!("{e:#}"))
                .and_then(|terminal| {
                    backend::pane_of(&terminal, &target)
                        .map(|pane| identity::pane_key(&pane))
                        .ok_or_else(|| {
                            "the backend started a terminal this window cannot show".to_owned()
                        })
                })
        };
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { start() }).await;
            let _ = this.update(cx, |app, cx| {
                if let Ok(pane) = &result {
                    app.made_here(pane, cx);
                    app.pending_select = Some((machine, pane.clone()));
                    // The world may already show it.
                    app.resolve_pending(cx);
                }
                done(app, result, cx);
            });
        })
        .detach();
    }

    /// The handle of a machine's connection, when the backend can run a program on its machines without a terminal (git
    /// facts, the installed agents, work trees and the folder check all ask it that way).
    ///
    /// # Parameters
    /// - `machine`: the machine's id.
    ///
    /// # Returns
    /// `None` while the machine's connection is not open, or when its backend has no `exec` (the pages then show nothing
    /// instead of an error).
    // TEST:exec::tests (dogr-hc) for the rule; the wiring is checked against the scratch core (crates/dogr-hc/tests/live.rs)
    pub(crate) fn exec_handle(&self, machine: &ScopedMachineId) -> Option<backend::Handle> {
        self.handles
            .of_machine(machine)
            .filter(|handle| dogr_hc::exec::can_exec(handle.as_ref()))
    }

    /// A folder that is only a convenience for a new terminal (the folder of the pane or the space it is made from), kept
    /// only where the machine's backend applies a folder.
    ///
    /// A folder the person typed is not passed through here: it is sent as it is, so that a backend that cannot honor it says
    /// so instead of starting the shell somewhere else.
    ///
    /// # Parameters
    /// - `machine`: the machine's key (empty for the one the core runs on).
    /// - `folder`: the folder that was found.
    ///
    /// # Returns
    /// The folder, or `None` when the machine is not open or its backend does not apply folders.
    // TEST:the wiring is checked against a scratch backend (`session::tests[a_backend_that_applies_nothing_gets_only_what_was_asked]` covers the rule)
    fn default_folder(&self, machine: &str, folder: Option<String>) -> Option<String> {
        let target = launch_target(&self.model.world, machine)?;
        let handle = self.handles.of_machine(&target)?;
        folder.filter(|_| handle.start_support().folder)
    }

    /// Ends a pane's program (the backend kills the terminal; the world then loses the pane).
    ///
    /// # Parameters
    /// - `key`: the pane's key.
    /// - `cx`: the view context.
    fn close_pane(&mut self, key: String, cx: &mut Context<Self>) {
        let Some(pane) = identity::parse_pane_key(&key) else {
            return;
        };
        let Some((handle, terminal)) = self.handles.terminal(&self.model.world, &pane) else {
            return;
        };
        cx.background_executor()
            .spawn(async move {
                // A terminal that is already gone needs no ending; the world drops its pane when the backend says so.
                // A Rex block is closed alone: the session and the other blocks in it stay as they are.
                let _ = handle.kill(&terminal, CallOptions::default());
            })
            .detach();
    }

    /// Writes `workspace.json` when something changed; a failure is shown in the settings panel instead of being lost.
    fn flush_store(&mut self) {
        match self.store.flush() {
            Ok(()) => {
                if matches!(self.notice, Some(Notice::SaveFailed(_))) {
                    self.notice = None;
                }
            }
            Err(why) => self.notice = Some(Notice::SaveFailed(why.to_string())),
        }
    }

    /// The name a machine is shown under: the person's own name for it, else the name the core gives it.
    ///
    /// # Parameters
    /// - `machine`: the machine.
    ///
    /// # Returns
    /// The name to show.
    // TEST:store::tests[a_machine_alias_is_kept_and_cleared]
    fn machine_title(&self, machine: &Machine) -> String {
        self.store
            .machine_alias(&machine.key())
            .map_or_else(|| machine.name.clone(), str::to_owned)
    }

    /// Opens the rename page of a machine inside the open details pop window, with the field filled with the current
    /// alias and the keyboard in it.
    ///
    /// # Parameters
    /// - `key`: the machine's key (see [`machine_key`]).
    /// - `window`: the window (the input needs it).
    /// - `cx`: the view context.
    fn open_rename(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        let current = self
            .store
            .machine_alias(&key)
            .unwrap_or_default()
            .to_owned();
        let placeholder = self
            .model
            .machine(&key)
            .map(|m| m.name.clone())
            .unwrap_or_default();
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder(placeholder);
            state.set_value(current, window, cx);
            state
        });
        // Enter saves, like the Save button.
        let enter_key = key.clone();
        cx.subscribe_in(
            &input,
            window,
            move |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.save_rename(&enter_key, window, cx);
                }
            },
        )
        .detach();
        let focus = input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        self.rename_input = Some(input);
        self.rename_emoji = self.store.emoji(&key);
        self.info_pop = Some(InfoPop::Rename { key });
        cx.notify();
    }

    /// Keeps the name typed in the rename page as the machine's alias (an empty field gives the core's name back) and
    /// returns to the details.
    ///
    /// # Parameters
    /// - `key`: the machine's key (see [`machine_key`]).
    /// - `window`: the window (the keyboard goes back to the pop window).
    /// - `cx`: the view context.
    fn save_rename(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = self
            .rename_input
            .as_ref()
            .map(|i| i.read(cx).value().to_string())
            .unwrap_or_default();
        self.store.set_machine_alias(key, &text);
        self.store.set_emoji(key, self.rename_emoji);
        // The machine's title and picture are shared with the other windows of the same core (and the phone).
        self.flush_shared_layout(cx);
        self.close_rename(key, window, cx);
    }

    /// Leaves the rename page for the details of the same machine.
    ///
    /// # Parameters
    /// - `key`: the machine's key (see [`machine_key`]).
    /// - `window`: the window (the keyboard goes back to the pop window, so that Esc still closes it).
    /// - `cx`: the view context.
    fn close_rename(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.rename_input = None;
        window.focus(&self.pop_focus, cx);
        self.info_pop = Some(InfoPop::Details {
            key: key.to_owned(),
            removing: false,
        });
        self.focus_pending = true;
        cx.notify();
    }

    /// Makes the core forget a machine (its terminals keep running there) and reads the machines again.
    ///
    /// # Parameters
    /// - `key`: the machine's key.
    /// - `after_hidden_core`: when removing the last remote machine of a hidden core, whether to keep or stop the
    ///   background daemon after removing the hidden record.
    /// - `cx`: the view context.
    fn remove_machine(
        &mut self,
        key: String,
        after_hidden_core: Option<HiddenCoreAfter>,
        cx: &mut Context<Self>,
    ) {
        let Some(machine) = identity::parse_machine_key(&key) else {
            return;
        };
        // A Rex server and a dogr-backend core are records of this window's own, not machines of herdr-core.
        if self.remove_rex_machine(&machine, cx) || self.remove_dgrn_machine(&machine, cx) {
            return;
        }
        let Some(handle) = self.handles.of_machine(&machine) else {
            return;
        };
        let forgotten = key;
        // The connection that owns the machine reads its list again.
        let owner = machine.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    handle
                        .machine_rm(machine.machine.as_str(), CallOptions::default())
                        .map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                match result {
                    Ok(()) => {
                        // Its local names, order and splits go with it.
                        app.store.forget_machine(&forgotten);
                        app.git.forget_machine(&forgotten);
                        app.gone.forget_machine(&forgotten);
                        app.flush_store();
                        if let Some(after) = after_hidden_core
                            && let Some(host_id) = dgrn_hosts::host_of(&owner)
                            && !app.is_fixed_core(host_id)
                            && let Some(host) = app
                                .store
                                .dgrn_hosts()
                                .iter()
                                .find(|h| h.id == host_id && h.hide_host)
                                .cloned()
                        {
                            app.drop_dgrn_host_record(&host.id, cx);
                            if after == HiddenCoreAfter::StopDaemon {
                                let tag = version_note::program_tag(host.kind().backend_kind());
                                cx.spawn(async move |this, cx| {
                                    let stopped = cx
                                        .background_executor()
                                        .spawn(async move { crate::dgrn_link::stop_core(&host) })
                                        .await;
                                    if let Err(why) = stopped {
                                        let _ = this.update(cx, |app, cx| {
                                            app.status = format!("stop {tag}: {why}");
                                            cx.notify();
                                        });
                                    }
                                })
                                .detach();
                            }
                        } else {
                            app.refresh_feed_of(&owner);
                        }
                    }
                    Err(why) => app.status = format!("remove machine: {why}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// What the settings panel shows now.
    fn panel_state(&self) -> PanelState {
        let (backends, backends_failure) = self.backends_view();
        let mut notices: Vec<String> = self
            .notice
            .iter()
            .map(|n| match n {
                Notice::Broken => t("desktop.settings.broken").to_string(),
                Notice::SaveFailed(why) => tf("desktop.settings.saveFailed", &[why]).to_string(),
            })
            .collect();
        if self.store_broken {
            notices.push(t("desktop.settings.workspaceBroken").to_string());
        }
        let notice = (!notices.is_empty()).then(|| notices.join("\n"));
        // The backends of the Full Disk Access section, and the one its drop-down starts on.
        let disk = self.disk_rows();
        PanelState {
            settings: self.settings.clone(),
            scratch: self.scratch,
            core: self.core_versions(),
            core_update: self.core_update.clone(),
            backend_update: self.backend_update.clone(),
            backends,
            backends_failure,
            dgrm: crate::dgrm_tool::row(&self.dgrm),
            // Only the Rex servers: an older dogr-backend core of this computer has its red version and its update button in
            // the backends table, and the reminder in the corner of the window.
            servers: self.older_servers(),
            disk: disk.clone(),
            disk_default: access_toast::disk_default(
                self.model
                    .selected_machine()
                    .map(|machine| backend::kind_of(&machine.id)),
                &disk,
            ),
            app_update: self.app_update.clone(),
            app_install: self.app_install.clone(),
            can_install: self.can_install,
            themes: self
                .catalog
                .entries()
                .iter()
                .map(|e| ThemeRow {
                    name: e.id.clone(),
                    preview: e.preview,
                    light: e.light,
                })
                .collect(),
            problems: self.catalog.problems().to_vec(),
            themes_dir: self.catalog.user_dir().map(|d| d.display().to_string()),
            config_dir: self.config_dir.as_ref().map(|d| d.display().to_string()),
            notice,
            shortcuts: shortcut_caps(),
        }
    }

    /// Opens the settings panel (also closes the "add a machine" panel: only one panel is open at a time).
    ///
    /// # Parameters
    /// - `anchor`: the element the pop window belongs to, in window coordinates ([`DogrApp::trigger`]).
    /// - `window`: the window (the panel's drop-downs need it).
    /// - `cx`: the view context.
    fn open_settings(
        &mut self,
        anchor: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings_panel.is_some() {
            return;
        }
        self.add = None;
        self.quick_panel = None;
        self.info_pop = None;
        self.pop_anchor = anchor;
        self.refresh_themes(cx);
        // The settings page has no input of its own that takes the keyboard, so the pop window does (Esc works then).
        window.focus(&self.pop_focus, cx);
        let (state, palette) = (self.panel_state(), self.palette.clone());
        let panel = cx.new(|cx| SettingsPanel::new(state, palette, window, cx));
        cx.subscribe_in(
            &panel,
            window,
            |this, _, event: &SettingsEvent, window, cx| {
                this.on_settings_event(event, window, cx);
            },
        )
        .detach();
        self.settings_panel = Some(panel);
        // The components table shows what is on this computer: look when the panel opens (off the window's thread).
        self.look_for_backends(window, cx);
        self.look_for_dgrm(false, window, cx);
        self.ask_for_newest_dgrm(window, cx);
        cx.notify();
    }

    /// Sends the current state to the open settings panel (after a choice was applied).
    ///
    /// # Parameters
    /// - `window`: the window (the panel's drop-downs need it).
    /// - `cx`: the view context.
    fn refresh_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.settings_panel.clone() else {
            return;
        };
        let (state, palette) = (self.panel_state(), self.palette.clone());
        panel.update(cx, |panel, cx| panel.show(state, palette, window, cx));
    }

    /// Does what the person chose in the settings panel.
    ///
    /// # Parameters
    /// - `event`: the choice.
    /// - `window`: the window.
    /// - `cx`: the view context.
    fn on_settings_event(
        &mut self,
        event: &SettingsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SettingsEvent::Theme(name) => self.apply_theme(name, cx),
            SettingsEvent::Language(code) => {
                self.settings.language = code.clone();
                crate::i18n::set_from_setting(code);
                self.save_settings();
            }
            SettingsEvent::FontSize(size) => self.set_font_size(*size, cx),
            SettingsEvent::CtrlVPastes(on) => self.set_ctrl_v_pastes(*on, cx),
            SettingsEvent::ReadPictures(on) => self.set_read_pictures(*on, cx),
            SettingsEvent::UiScale(percent) => self.set_ui_scale(*percent, cx),
            SettingsEvent::Notify(rules) => {
                // The panel only offers steps in range, but a stored value is cleaned the same way on load.
                self.settings.notify = (*rules).valid();
                self.save_settings();
            }
            SettingsEvent::WorktreeParent(text) => {
                self.settings.worktree_parent = settings::clean_worktree_parent(text);
                self.save_settings();
            }
            SettingsEvent::ThemesOpened => self.refresh_themes(cx),
            SettingsEvent::InstallBackend(kind) => self.install_backend(*kind, window, cx),
            SettingsEvent::UpdateBackend(kind) => match kind {
                BackendKind::DogrBackend => self.update_dgrn_now(window, cx),
                BackendKind::Rex => self.update_rex_program(window, cx),
                _ => self.update_core_now(window, cx),
            },
            SettingsEvent::InstallDgrm(step) => self.install_dgrm(*step, window, cx),
            SettingsEvent::CheckUpdate => self.check_for_update(true, cx),
            SettingsEvent::UpdateCheck(on) => {
                self.settings.update_check = *on;
                self.save_settings();
            }
            SettingsEvent::UpdatePreview(on) => {
                if self.settings.update_preview != *on {
                    self.settings.update_preview = *on;
                    self.save_settings();
                    // Re-check immediately on the new channel unless an install is actively running or ready to restart.
                    if !matches!(
                        self.app_install,
                        Some(
                            crate::app_install::Install::Working(..)
                                | crate::app_install::Install::Ready(_)
                        )
                    ) {
                        self.clear_failed_install(cx);
                        self.start_update_check(true, true, cx);
                    }
                }
            }
            SettingsEvent::OpenRelease => self.open_release(),
            SettingsEvent::OpenWhatsNew => self.open_whats_new(),
            SettingsEvent::InstallUpdate => self.install_update(cx),
            SettingsEvent::DownloadUpdate => self.download_update(cx),
            SettingsEvent::FinishUpdate => self.finish_update(cx),
        }
        self.refresh_settings(window, cx);
        cx.notify();
    }

    /// Reads the person's themes folder again. A changed file of the theme in use shows at once; one that broke leaves the
    /// window as it is, or brings back the shipped theme it replaced.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    fn refresh_themes(&mut self, cx: &mut Context<Self>) {
        if self.catalog.refresh() {
            let name = self.settings.theme.clone();
            self.apply_theme(&name, cx);
        }
    }

    /// Switches to another theme: the window, the toolkit's controls and every open terminal. Saves the choice.
    ///
    /// # Parameters
    /// - `name`: the theme's name; an unknown name changes nothing.
    /// - `cx`: the view context.
    fn apply_theme(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(tokens) = self.catalog.theme(name) else {
            return;
        };
        self.palette = Palette::new(&tokens);
        self.terminal_theme = palette::terminal_theme(&tokens);
        palette::apply_to_toolkit(&tokens, cx);
        for pane in self.panes.values() {
            let theme = self.terminal_theme.clone();
            pane.view.update(cx, |view, cx| view.set_theme(theme, cx));
        }
        // The clipboard panel draws with the window's colours too.
        if let Some(open) = &self.clip {
            let palette = self.palette.clone();
            open.panel
                .update(cx, |panel, cx| panel.set_palette(palette, cx));
        }
        self.theme_conversations(cx);
        if self.settings.theme != name {
            self.settings.theme = name.to_owned();
            self.save_settings();
        }
        cx.notify();
    }

    /// Changes the terminal text size of every open terminal and of the ones opened later. Saves the choice.
    ///
    /// # Parameters
    /// - `size`: points; it is brought into the allowed range.
    /// - `cx`: the view context.
    fn set_font_size(&mut self, size: f32, cx: &mut Context<Self>) {
        let size = settings::clamp_font_size(size);
        if (size - self.settings.font_size).abs() < f32::EPSILON {
            return;
        }
        self.settings.font_size = size;
        for pane in self.panes.values() {
            pane.view
                .update(cx, |view, cx| view.set_font_size(size, cx));
        }
        self.size_conversations(size, cx);
        self.save_settings();
        cx.notify();
    }

    /// Saves the Windows paste setting and applies it to open panes without reattaching their terminals.
    ///
    /// # Parameters
    /// - `on`: whether plain Ctrl+V should paste.
    /// - `cx`: the view context for updating the panes.
    fn set_ctrl_v_pastes(&mut self, on: bool, cx: &mut Context<Self>) {
        if !settings::HAS_CTRL_V_PASTE_SWITCH || on == self.settings.ctrl_v_pastes {
            return;
        }
        self.settings.ctrl_v_pastes = on;
        for pane in self.panes.values() {
            pane.view.update(cx, |view, _| view.ctrl_v_pastes = on);
        }
        self.save_settings();
    }

    /// Saves whether small pictures show beside an agent's `read` lines. Every open terminal is asked to paint again; the
    /// per-frame wiring (`set_read_context`) then gives it or takes away the way to read files.
    ///
    /// # Parameters
    /// - `on`: whether the pictures show.
    /// - `cx`: the view context.
    // TEST:settings::tests[an_old_file_shows_read_pictures_by_default]; the switch is checked in a real window
    fn set_read_pictures(&mut self, on: bool, cx: &mut Context<Self>) {
        if on == self.settings.read_pictures {
            return;
        }
        self.settings.read_pictures = on;
        for pane in self.panes.values() {
            pane.view.update(cx, |_, cx| cx.notify());
        }
        self.save_settings();
        cx.notify();
    }

    /// Sets the scale of the interface text, keeps it and applies it at the next paint (see [`DogrApp::render`]).
    ///
    /// The side columns keep their share of the text they hold: their widths are carried to the new scale, so a column
    /// the person made twice as wide as the minimum is still twice as wide.
    ///
    /// # Parameters
    /// - `percent`: the scale in percent; it is brought onto the steps of the allowed range.
    /// - `cx`: the view context.
    // TEST:settings[the_ui_scale_stays_on_its_steps], layout::tests[the_limits_follow_the_interface_scale]
    fn set_ui_scale(&mut self, percent: u32, cx: &mut Context<Self>) {
        let percent = settings::clamp_ui_scale(percent);
        if percent == self.settings.ui_scale {
            return;
        }
        self.settings.ui_scale = percent;
        self.side_widths = self.side_widths.rescaled(self.settings.ui_factor());
        self.save_settings();
        cx.notify();
    }

    /// Writes the settings file; a failure is shown in the settings panel instead of being lost.
    fn save_settings(&mut self) {
        let Some(dir) = &self.config_dir else {
            return;
        };
        match self.settings.save(dir) {
            Ok(()) => {
                if matches!(self.notice, Some(Notice::SaveFailed(_))) {
                    self.notice = None;
                }
            }
            Err(why) => self.notice = Some(Notice::SaveFailed(why.to_string())),
        }
    }

    /// Starts the app again with the same arguments and environment, then quits this one. The new one reads the saved
    /// settings, which is how a changed session takes effect. If it cannot start, this one stays and says why.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    fn restart(&mut self, cx: &mut Context<Self>) {
        self.restart_exe(None, cx);
    }

    /// Starts either `exe` or the current executable with the same arguments and environment, then quits this one.
    /// Passing `exe` explicitly avoids relying on `current_exe()` after Windows renames the running `.exe` aside or
    /// Linux replaces the active `dogr-app` inode (causing `/proc/self/exe` to carry ` (deleted)`).
    ///
    /// # Parameters
    /// - `exe`: explicit path to launch, or `None` to spawn `std::env::current_exe()`.
    /// - `cx`: the view context.
    pub(super) fn restart_exe(&mut self, exe: Option<&std::path::Path>, cx: &mut Context<Self>) {
        let target = match exe {
            Some(path) => Ok(path.to_path_buf()),
            None => std::env::current_exe(),
        };
        let started = target.and_then(|path| {
            std::process::Command::new(path)
                .args(std::env::args_os().skip(1))
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
        });
        match started {
            // Quitting drops the scratch session of this run (see `main`).
            Ok(_) => cx.quit(),
            Err(why) => self.notice = Some(Notice::SaveFailed(why.to_string())),
        }
    }

    /// Opens the "add a machine" panel by itself when there is nothing to show yet: no core on the list (the first start
    /// of the app) and no Rex server. The panel opens on herdr-core and "This computer", so the usual first step is one
    /// press of the add button. A run tied to one core by the environment always has that core, so it never asks.
    ///
    /// # Parameters
    /// - `window`: the window (the panel's inputs need it).
    /// - `cx`: the view context.
    // TEST:ui[the_add_panel_opens_by_itself_only_when_there_is_nothing_to_show]
    pub fn open_add_when_empty(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !add_opens_by_itself(self.core_hosts().len(), self.store.rex_hosts().len()) {
            return;
        }
        // The panel is a dialog in the middle of the window: it has no button to point at, so the anchor is not used.
        self.open_add(Bounds::default(), window, cx);
    }

    /// Opens the "add a machine" panel.
    ///
    /// # Parameters
    /// - `anchor`: the element the pop window belongs to, in window coordinates ([`DogrApp::trigger`]).
    /// - `window`: the window (the panel's inputs need it).
    /// - `cx`: the view context.
    fn open_add(&mut self, anchor: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if self.add.is_some() {
            return;
        }
        self.settings_panel = None;
        self.quick_panel = None;
        self.info_pop = None;
        self.pop_anchor = anchor;
        let palette = self.palette.clone();
        let rex_hosts = self.store.rex_hosts().to_vec();
        // Every core of the list counts, the one a run is tied to too: a second session of the same program is refused.
        let dgrn_hosts = self.core_hosts();
        // The cores that are connected can add a machine over ssh.
        let cores = self.through_cores();
        let panel = cx.new(|cx| AddPanel::new(cores, rex_hosts, dgrn_hosts, palette, window, cx));
        cx.subscribe(&panel, |this, _, event: &AddEvent, cx| match event {
            AddEvent::Added { through } => {
                this.pending_core_add = None;
                this.temp_hidden_core = None;
                this.close_add(cx);
                // The core that added the machine is the one that reads its world again.
                this.refresh_core_feed(through);
            }
            AddEvent::AddedRex { host } => {
                this.close_add(cx);
                this.add_rex_host(host.clone(), cx);
            }
            AddEvent::AddedCore { host } => {
                this.pending_core_add = None;
                this.temp_hidden_core = None;
                this.close_add(cx);
                this.add_dgrn_host(host.clone(), cx);
            }
            AddEvent::EnsureCore { kind } => {
                this.ensure_core_for_add(*kind, cx);
            }
            AddEvent::ShowCoreHost { id, name } => {
                this.pending_core_add = None;
                this.temp_hidden_core = None;
                this.close_add(cx);
                this.show_dgrn_host(id, name, cx);
            }
            AddEvent::Cancelled => this.close_add(cx),
            AddEvent::RunInTerminal { through, argv } => {
                this.pending_core_add = None;
                this.temp_hidden_core = None;
                this.close_add(cx);
                // Prefer opening the terminal on the core that asked for it, falling back to any visible local core.
                // Only if no local core card is visible at all, reveal `through` so the terminal pane is usable.
                let mut machine = core_host_key(&this.model.world, through);
                if machine.is_empty() && launch_target(&this.model.world, "").is_none() {
                    this.show_dgrn_host(through, "", cx);
                    machine = core_host_key(&this.model.world, through);
                }
                this.start_terminal(machine, argv.clone(), cx);
            }
        })
        .detach();
        self.add = Some(panel);
        cx.notify();
    }

    /// Closes the "add a machine" panel and gives the keyboard back to the terminal.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    fn close_add(&mut self, cx: &mut Context<Self>) {
        self.add = None;
        self.cancel_pending_core_add(cx);
        self.focus_pending = true;
        cx.notify();
    }

    /// Closes whatever pop window is open (a click outside it, or Esc).
    ///
    /// # Parameters
    /// - `cx`: the view context.
    fn close_pop(&mut self, cx: &mut Context<Self>) {
        // An install or a start of Rex runs in the add page: the page stays, so that its result is not lost.
        if self
            .add
            .as_ref()
            .is_some_and(|panel| panel.read(cx).is_working())
        {
            return;
        }
        self.add = None;
        self.cancel_pending_core_add(cx);
        self.settings_panel = None;
        self.quick_panel = None;
        self.info_pop = None;
        self.rename_input = None;
        self.folder_form = None;
        self.removal = remove_area::RemovalForm::default();
        if self.restoring.busy {
            // Keep `busy` and `target` while git worktree add finishes in the background.
            self.restoring.problem = None;
        } else {
            self.restoring = missing_area::RestoreForm::default();
        }
        self.new_form = None;
        self.group_form = None;
        self.focus_pending = true;
        cx.notify();
    }

    /// Whether a pop window is open (the terminal does not take the keyboard back while one is).
    fn pop_open(&self) -> bool {
        self.add.is_some()
            || self.settings_panel.is_some()
            || self.quick_panel.is_some()
            || self.info_pop.is_some()
    }

    /// Whether the open pop window is a dialog in the middle of the window instead of a window with an arrow.
    ///
    /// The rule (the owner's decision of 2026-11-28): a page where the person fills in a form or answers a question
    /// that cannot be undone is a dialog; a quick action tied to an element, or an explanation of that element, keeps
    /// its arrow. So these are centred: the settings page, the "add a machine" page, the "new workspace" page, the
    /// forms of a card's menu (new worktree, open worktree), and the three "remove?" questions (machine, workspace,
    /// pane). The first page of a card's menu, the details, the rename pages, the red question mark and the
    /// pane's menu keep the arrow.
    ///
    /// # Returns
    /// `true` when the open pop window should be drawn in the middle.
    // TEST:ui[pop_windows_are_centred_by_what_they_ask]
    fn pop_centered(&self) -> bool {
        if self.add.is_some() || self.settings_panel.is_some() || self.quick_panel.is_some() {
            return true;
        }
        info_pop_is_centered(self.info_pop.as_ref())
    }

    /// Opens a small pop window of a machine, workspace or pane, pointing at the middle of the element that was used
    /// (not at the exact spot of the click). Another pop window that is open closes: only one is open at a time.
    ///
    /// # Parameters
    /// - `pop`: what to show.
    /// - `anchor`: the element to point at, in window coordinates ([`DogrApp::trigger`]).
    /// - `window`: the window (the keyboard goes to the pop window, so Esc works).
    /// - `cx`: the view context.
    fn open_info(
        &mut self,
        pop: InfoPop,
        anchor: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.add = None;
        self.settings_panel = None;
        self.quick_panel = None;
        self.rename_input = None;
        self.new_form = None;
        self.group_form = None;
        self.info_pop = Some(pop);
        self.pop_anchor = anchor;
        window.focus(&self.pop_focus, cx);
        cx.notify();
    }

    /// The pop window that holds the open panel, if one is open.
    ///
    /// # Parameters
    /// - `cx`: the view context (the closing handler needs this window's entity).
    ///
    /// # Returns
    /// The element to put over the screen, or `None` when no panel is open.
    fn pop_window(&self, cx: &mut Context<Self>) -> Option<PopWindow> {
        // The header buttons open their page below themselves (the window flips it above when it does not fit). The
        // details of a machine, workspace or pane open to the RIGHT of the card or row that was used: those are tall
        // pages, and under a card in the left columns there is rarely room, so a panel pushed back over its own
        // trigger would lose the arrow.
        let (content, width, side) = if let Some(add) = &self.add {
            (
                add.clone().into_any_element(),
                self.scaled(480.0),
                ArrowDir::Auto,
            )
        } else if let Some(settings) = &self.settings_panel {
            // The settings page is a dialog in the middle of the window (see `pop_centered`).
            (
                settings.clone().into_any_element(),
                self.scaled(SETTINGS_WIDTH),
                ArrowDir::Auto,
            )
        } else if let Some(quick) = &self.quick_panel {
            // The editor of the quick commands is a dialog in the middle too.
            (
                quick.clone().into_any_element(),
                self.scaled(float_area::QUICK_WIDTH),
                ArrowDir::Auto,
            )
        } else {
            // A small pop window of a card or row; `?` ends the function when none is open.
            let info = self.info_pop.clone()?;
            // The menu of a pane is a short list at the pointer; the others are tall pages that
            // open to the right of the card or row.
            let (width, side) = match info {
                // The menu of a quick terminal has a longer row ("Add to pane area").
                InfoPop::PaneMenu { ref address } => {
                    let width = if self.float_kind_of(address) == Some(float_area::FloatKind::Quick)
                    {
                        terminal_area::QUICK_MENU_WIDTH
                    } else {
                        terminal_area::PANE_MENU_WIDTH
                    };
                    (self.scaled(width), ArrowDir::Auto)
                }
                // The machine picker of a merged list is a short list under its plus.
                InfoPop::GroupMachine => (self.scaled(260.0), ArrowDir::Auto),
                // A form is wider than a question; neither has an arrow (see `pop_centered`).
                InfoPop::NewSpace { .. }
                | InfoPop::Menu { .. }
                | InfoPop::GroupEdit
                | InfoPop::Space {
                    page: Page::Folder, ..
                } if self.pop_centered() => (self.scaled(FORM_WIDTH), ArrowDir::Auto),
                _ if self.pop_centered() => (self.scaled(QUESTION_WIDTH), ArrowDir::Auto),
                _ => (self.scaled(340.0), ArrowDir::Left),
            };
            (self.info_content(&info, cx), width, side)
        };
        let app = cx.entity();
        let pop = PopWindow::new(
            self.pop_anchor,
            self.palette.clone(),
            self.pop_focus.clone(),
            move |_, cx| app.update(cx, |this, cx| this.close_pop(cx)),
            content,
        )
        .width(width)
        // The pages grow with the interface scale; the window still caps the height (and the page scrolls past it).
        .max_height(if self.pop_centered() {
            f32::MAX
        } else {
            self.scaled(POP_MAX_HEIGHT)
        })
        .arrow(side);
        // The settings page keeps its groups and its repository address in sight under the scrolling page (the add page
        // is checked first, as the content above is: only one panel shows at a time).
        let pop = if self.add.is_none() && self.settings_panel.is_some() {
            let (footer, height) = self.community_footer();
            pop.footer(footer, height)
        } else {
            pop
        };
        // Forms and questions open in the middle of the window, not next to the element that was pressed. The settings
        // page hangs from the top centre instead, so that its top edge stays put while its tabs change in height.
        let settings_shown = self.add.is_none() && self.settings_panel.is_some();
        Some(if self.pop_centered() {
            if settings_shown {
                pop.centered().top()
            } else {
                pop.centered()
            }
        } else {
            pop
        })
    }

    /// A length that holds text or an icon, at the interface scale of the settings. Text that is sized in rem (`text_xs`,
    /// `text_sm`, the spacing steps) follows the scale by itself through the window's rem size; a box that is given in
    /// pixels must be scaled by hand, or a larger text would not fit in it.
    ///
    /// # Parameters
    /// - `value`: the length at a scale of 100 %, in logical pixels.
    ///
    /// # Returns
    /// The length at the scale in use.
    // TEST:settings[the_ui_scale_stays_on_its_steps]
    pub(super) fn ui(&self, value: f32) -> Pixels {
        px(self.scaled(value))
    }

    /// The same as [`DogrApp::ui`] for a length that is kept as a plain number (a window's width).
    ///
    /// # Parameters
    /// - `value`: the length at a scale of 100 %, in logical pixels.
    pub(super) fn scaled(&self, value: f32) -> f32 {
        value * self.settings.ui_factor()
    }

    /// A canvas that notes where the element around it is drawn, so a pop window can point at its middle. Put it among
    /// the children of the element (it is absolute and covers its parent, and takes no part in the layout or the clicks).
    ///
    /// # Parameters
    /// - `key`: the name the click handler asks for ([`DogrApp::trigger`]); unique among what is on screen.
    fn track(&self, key: impl Into<String>) -> impl IntoElement {
        let anchors = self.anchors.clone();
        let key = key.into();
        canvas(
            move |bounds, _, _| {
                anchors.borrow_mut().insert(key.clone(), bounds);
            },
            |_, (), _, _| {},
        )
        .absolute()
        .size_full()
    }

    /// Where a tracked element was last drawn: the trigger a pop window points at.
    ///
    /// # Parameters
    /// - `key`: the name given to [`DogrApp::track`].
    /// - `window`: the window (the fallback is under its top bar, in the middle).
    ///
    /// # Returns
    /// The element's bounds; a one-pixel place under the top bar when it is not on screen (its column is folded away),
    /// so the panel still opens somewhere sensible.
    fn trigger(&self, key: &str, window: &Window) -> Bounds<Pixels> {
        match self.anchors.borrow().get(key) {
            Some(b) if b.size.width > px(0.0) => *b,
            _ => pop_window::around(point(
                window.viewport_size().width / 2.0,
                self.ui(BAR_HEIGHT),
            )),
        }
    }

    /// The thin bar at the top of a column.
    ///
    /// # Parameters
    /// - `title`: the left side.
    /// - `right`: what goes at the right end, if anything.
    /// - `cx`: the view context (the gap between the two drags the window on macOS).
    fn bar(
        &self,
        title: impl IntoElement,
        right: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = &self.palette;
        h_flex()
            .h(self.ui(BAR_HEIGHT))
            .flex_none()
            .px_3()
            .gap_2()
            .items_center()
            .justify_between()
            .border_b_1()
            .border_color(p.border)
            .child(title)
            // The gap between the title and the buttons drags the window (macOS only).
            .children(
                chrome_area::OWN_EDGE
                    .then(|| self.drag_handle(div().flex_1().min_w_0().h_full(), cx)),
            )
            .children(right)
    }

    /// A small square button with a picture (a plus). The picture is an SVG icon of the same size and box as the other
    /// icons of the headers (the gear, the switches), so they line up; a text glyph sat on another baseline.
    ///
    /// # Parameters
    /// - `id`: the element's id.
    /// - `icon`: the picture.
    /// - `tip`: what the button does, shown as a hover hint.
    /// - `action`: what a click does.
    /// - `cx`: the view context (the click handler).
    fn icon_button(
        &self,
        id: impl Into<ElementId>,
        icon: IconName,
        tip: SharedString,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = &self.palette;
        let id = id.into();
        let key = id.to_string();
        div()
            .id(id)
            .size(self.ui(22.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_sm()
            .text_color(p.muted)
            .hover(|s| s.bg(p.hover).text_color(p.foreground))
            .cursor_pointer()
            .tip(self, cx, key, tip)
            .on_click(cx.listener(move |this, _, window, cx| {
                // The card below a button must not take the click as its own.
                cx.stop_propagation();
                action(this, window, cx);
            }))
            .child(Icon::new(icon).size_4())
    }

    /// A small coloured status dot: a full circle (a square for a commander), which blinks when the agent is working and is
    /// dimmed when it is idle (see [`crate::status_dot`]).
    ///
    /// # Parameters
    /// - `colour`: the dot's colour, a theme colour.
    /// - `look`: how to draw it (solid, blinking, dimmed).
    /// - `shape`: round, or square for a commander.
    // TEST:status_dot[a_drawn_working_dot_asks_for_the_next_frame_once, a_dot_looks_by_its_level_and_status]
    fn dot(colour: Hsla, look: crate::status_dot::DotLook, shape: DotShape) -> Div {
        crate::status_dot::status_dot(colour, look, shape)
    }

    /// How many status dots fit in one row of a card that sits in a column.
    ///
    /// # Parameters
    /// - `column`: the width of the column in logical pixels.
    /// - `inset`: what the card and the list around it take from both sides together, at a scale of 100 %.
    ///
    /// # Returns
    /// The number of dots of a row (at least one).
    // TEST:agent_dots[a_row_holds_as_many_dots_as_the_width_allows]
    pub(super) fn dots_in_row(&self, column: f32, inset: f32) -> usize {
        // The gap between dots is `gap_1`, a quarter of the text size, so it follows the interface scale; two more
        // pixels are kept free so that a row the estimate lets fill the width cannot touch the card's edge.
        let gap = self.scaled(4.0);
        agent_dots::dots_per_row(column - self.scaled(inset) - 2.0, gap)
    }

    /// The theme colour of a pane's status.
    ///
    /// # Parameters
    /// - `status`: what the pane's program is doing.
    fn status_colour(&self, status: AgentStatus) -> Hsla {
        let p = &self.palette;
        match status {
            AgentStatus::Working => p.working,
            AgentStatus::Blocked => p.blocked,
            AgentStatus::Done => p.done,
            AgentStatus::Idle | AgentStatus::Unknown => p.idle,
        }
    }

    /// The colour and the look of one pane's dot. The one place for it: the row, the search panel and the memory of the
    /// fades must say the same, or a dot fades from a colour it never had.
    ///
    /// # Parameters
    /// - `status`: what the pane is drawn with.
    /// - `failed`: whether its program failed; a failed one is red and solid whatever its status says.
    ///
    /// # Returns
    /// The theme colour and how the dot is drawn.
    // TEST:status_dot[a_dot_looks_by_its_level_and_status]
    fn pane_dot(&self, status: AgentStatus, failed: bool) -> (Hsla, crate::status_dot::DotLook) {
        let colour = if failed {
            self.palette.blocked
        } else {
            self.status_colour(status)
        };
        (
            colour,
            crate::status_dot::DotLook::of_status(status, failed),
        )
    }

    /// Notes the dot of every agent pane for its fade (see [`crate::status_dot::note_status_dot`]).
    // TEST:unseen[every_agent_pane_has_a_dot_with_the_status_it_is_drawn_with]
    fn note_pane_dots(&self) {
        for (key, status, failed) in self.unseen.agent_dots(&self.model.world.machines) {
            let (colour, look) = self.pane_dot(status, failed);
            crate::status_dot::note_status_dot(&key, colour, look);
        }
    }

    /// The machines column.
    ///
    /// # Parameters
    /// - `cx`: the view context (the click handlers).
    fn machines_column(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.palette;
        let cards: Vec<_> = self
            .model
            .world
            .machines
            .iter()
            .enumerate()
            .map(|(index, machine)| self.machine_card(index, machine, cx))
            .collect();
        let add = self
            .icon_button(
                "add-machine",
                IconName::Plus,
                t("machines.empty.action"),
                |this, window, cx| {
                    let anchor = this.trigger(ADD_KEY, window);
                    this.open_add(anchor, window, cx);
                },
                cx,
            )
            .child(self.track(ADD_KEY));
        let groups = self.visible_groups();
        // No machine at all: say so and offer the one thing to do about it.
        let body: AnyElement = if cards.is_empty() {
            v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_2()
                .p_4()
                .text_center()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(t("machines.empty.title")),
                )
                .child(div().text_color(p.muted).child(t("machines.empty.detail")))
                .child(
                    // The button is also what the "add a machine" window points at: the list has no plus of its own now.
                    div()
                        .relative()
                        .child(
                            Button::new("empty-add")
                                .primary()
                                .label(t("machines.empty.action"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let anchor = this.trigger(ADD_KEY, window);
                                    this.open_add(anchor, window, cx);
                                })),
                        )
                        .child(self.track(ADD_KEY)),
                )
                .into_any_element()
        } else {
            // The groups come first, then the label of the machines with the plus that adds one (as on the phone).
            let mut items = self.groups_block(&groups, cx);
            items.push(
                self.section_label(t("stage.machines"), add, cx)
                    .into_any_element(),
            );
            items.extend(cards.into_iter().map(IntoElement::into_any_element));
            // A scroll bar sits at its right edge (shown while it scrolls, see `palette::apply_to_toolkit`).
            v_flex()
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .p_2()
                // Room under the last card for the corner buttons.
                .pb(px(columns_area::CORNER_ROOM))
                .gap_2()
                .children(items)
                .into_any_element()
        };
        // The counts of groups and machines stand where the title was, one above the other like the Spaces header's
        // (the groups on top, the machines under them); a column too narrow for the words says them in letters.
        let (group_count, machine_count) = (groups.len(), self.model.world.machines.len());
        let (groups_line, machines_line) = (
            tf("machines.count.groups %lld", &[&group_count]),
            tf("machines.count.machines %lld", &[&machine_count]),
        );
        let words = layout::counts_fit(
            self.side_widths.machines,
            self.side_widths.scale,
            0,
            [&groups_line, &machines_line],
        );
        let counts: AnyElement = if words {
            v_flex()
                .min_w_0()
                .overflow_hidden()
                .text_color(p.muted)
                .text_size(self.ui(layout::COUNT_TEXT))
                .line_height(self.ui(spaces_area::COUNT_LINE))
                .child(self.clipped(cx, "machines-count-groups", groups_line, 1, None))
                .child(self.clipped(cx, "machines-count-machines", machines_line, 1, None))
                .into_any_element()
        } else {
            self.clipped(
                cx,
                "machines-count-letters",
                SharedString::from(format!("G{group_count}\u{b7}M{machine_count}")),
                1,
                None,
            )
            .text_color(p.muted)
            .text_size(self.ui(layout::COUNT_TEXT))
            .font_weight(FontWeight::SEMIBOLD)
            .into_any_element()
        };
        v_flex()
            .size_full()
            .bg(p.popover)
            // On macOS a strip with the window buttons, the app's picture, its name and the settings gear stands over
            // the header (the header keeps its place below it). Other systems have no strip, so the gear (it opens the
            // settings, also Cmd+, / Ctrl+,) is at the right end of the header there.
            .children(self.window_strip(layout::First::Machines, cx))
            .child(self.bar(
                counts,
                (!chrome_area::OWN_EDGE).then(|| {
                    h_flex()
                        .gap_1()
                        .child(self.settings_gear(cx))
                        .into_any_element()
                }),
                cx,
            ))
            .child(body)
            .into_any_element()
    }

    /// The state of a machine's line as a picture, a word and a colour (the same on its card and in its details).
    ///
    /// # Parameters
    /// - `machine`: the machine (a core of this computer has a connection line like any other).
    ///
    /// # Returns
    /// The picture, the word (a translated text) and the theme colour of the state.
    fn machine_state(&self, machine: &Machine) -> (IconName, SharedString, Hsla) {
        let p = &self.palette;
        match &machine.link {
            LinkState::Connected => (IconName::CircleCheck, t("machines.state.online"), p.accent),
            LinkState::Connecting => (IconName::Loader, t("machines.state.connecting"), p.working),
            LinkState::NeedsLogin => (
                IconName::CircleAlert,
                t("desktop.machines.state.needsLogin"),
                p.blocked,
            ),
            // A state the library does not know is no news of a working link: it is shown as not reached.
            _ => (IconName::CircleX, t("machines.state.offline"), p.idle),
        }
    }

    /// How a machine is reached, in words of the screens: "This computer", "SSH" or "Command".
    ///
    /// # Parameters
    /// - `machine`: the machine.
    fn machine_route(machine: &Machine) -> SharedString {
        // The host of a dogr-backend core is on this computer too, so its card does not say "SSH".
        if machine.is_on_this_computer() {
            t("desktop.machines.route.local")
        } else if machine.via_command() {
            t("desktop.machines.route.command")
        } else {
            t("add.method.ssh")
        }
    }

    /// The theme colour of an agent level (a dot on a machine card).
    ///
    /// # Parameters
    /// - `level`: how urgent the agent is.
    fn level_colour(&self, level: Level) -> Hsla {
        let p = &self.palette;
        match level {
            Level::Needs => p.blocked,
            Level::Ready => p.done,
            Level::Working => p.working,
            Level::Recent => p.idle,
        }
    }

    /// The dots of a machine's agents: one per agent while there are few, else one count per level.
    ///
    /// # Parameters
    /// - `machine`: the machine.
    /// - `surfaces`: the layers under the dots, bottom one first (the column, then the card), which the stacked idle dots
    ///   are coloured from.
    ///
    /// # Returns
    /// The element, or `None` when the machine has no agent.
    ///
    /// TEST:agent_dots[a_row_is_filled_before_the_next_one_starts, a_full_plan_turns_into_counts]
    fn agent_dots(&self, machine: &Machine, surfaces: &[Hsla]) -> Option<AnyElement> {
        let dots = agent_dots::dots(machine, &self.unseen, &self.commanders);
        // The card's room: the column minus the list's padding and the card's padding and border (two of each side).
        let per_row = self.dots_in_row(self.column_px.0, 34.0);
        self.dots_view(&dots, per_row, MAX_ROWS, surfaces)
    }

    /// One machine's card: its name and route, how far it can be reached, and what runs on it.
    ///
    /// A click chooses the machine (and, on a machine that was not chosen, its first space and pane); a click on its
    /// name (underlined while the pointer is on it) or a right click opens its details; the red question mark of an
    /// offline machine says why it cannot be reached.
    ///
    /// # Parameters
    /// - `index`: the card's place in the column (for the element id).
    /// - `machine`: the machine.
    /// - `cx`: the view context (the click handlers).
    fn machine_card(
        &self,
        index: usize,
        machine: &Machine,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = &self.palette;
        let key = machine_key(machine).to_owned();
        // A chosen group lights only the group's card, not the machine that happens to be inside it (as on the phone).
        let chosen = self.model.selection.group.is_none()
            && self.model.selection.machine.as_deref() == Some(key.as_str());
        let (state_icon, state_text, state_colour) = self.machine_state(machine);
        // Where it is: nothing to say for this computer beyond its name; an added machine shows how it is reached.
        let address = if machine.is_on_this_computer() {
            t("desktop.machines.route.local")
        } else if machine.target().is_empty() {
            Self::machine_route(machine)
        } else {
            SharedString::from(machine.target().to_owned())
        };
        // A machine with a name of the person's own keeps the core's name beside the address, in brackets.
        let title = self.machine_title(machine);
        let address = if title == machine.name {
            address
        } else {
            SharedString::from(format!("{address} ({})", machine.name))
        };
        let route_icon = if machine.is_on_this_computer() {
            IconName::HardDrive
        } else {
            IconName::Globe
        };
        // The question mark is for a machine that cannot be reached; a machine that is still dialling has nothing to explain.
        let why_key = (!matches!(machine.link, LinkState::Connected | LinkState::Connecting))
            .then(|| key.clone());
        let counts = tf(
            "machines.counts %lld %lld",
            &[&machine.workspaces.len(), &machine.pane_count()],
        );
        // The same layers as the card's own (the column's colour, then the card's tint, see `.bg(...)` below), for the idle
        // dots.
        let dots = self.agent_dots(
            machine,
            &[p.popover, if chosen { p.selected } else { p.raised }],
        );
        // What a click on the card does, for the hint of a text that is cut (the card is one click target).
        let open_note = || Some(t("desktop.hint.openMachine"));
        let select_key = key.clone();
        let info_key = key.clone();
        let menu_key = key.clone();
        let why_button = why_key.map(|why_key| {
            div()
                .id(("machine-why", index))
                .size(self.ui(16.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .border_1()
                .border_color(p.blocked)
                .text_xs()
                .text_color(p.blocked)
                .cursor_pointer()
                .hover(|s| s.bg(p.hover))
                .tip(self, cx, format!("machine-why-{index}"), t("offline.why"))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    let pop = InfoPop::Why {
                        key: why_key.clone(),
                    };
                    let anchor = this.trigger(&format!("machine-why:{why_key}"), window);
                    this.open_info(pop, anchor, window, cx);
                }))
                .child("?")
                .child(self.track(format!("machine-why:{key}")))
        });
        v_flex()
            .id(("machine", index))
            .gap_1()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(if chosen { p.accent } else { p.border })
            .bg(if chosen { p.selected } else { p.raised })
            .hover(|s| s.bg(p.hover))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                // Choosing another machine takes its first space and pane; the chosen one stays as it is.
                this.model.select_machine(&select_key);
                this.model.select_first_pane();
                this.focus_pending = true;
                this.ensure_attached(cx);
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                    let pop = InfoPop::Details {
                        key: menu_key.clone(),
                        removing: false,
                    };
                    // A right click anywhere on the card points at the middle of the whole card.
                    let anchor = this.trigger(&format!("machine-card:{menu_key}"), window);
                    this.open_info(pop, anchor, window, cx);
                }),
            )
            .child(self.track(format!("machine-card:{key}")))
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    // The round mark of the machine (its emoji, or a coloured circle with its first letter).
                    .child(self.machine_badge(machine, MACHINE_BADGE))
                    // The name takes two lines at most, then is cut with an ellipsis. A click on it opens the machine's
                    // details (the card's own click, which chooses the machine, does not run).
                    .child(
                        self.clipped(
                            cx,
                            format!("machine-title:{key}"),
                            title,
                            2,
                            Some(t("machine.details.openHint")),
                        )
                        .flex_1()
                        .font_weight(FontWeight::SEMIBOLD)
                        .link()
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            // The card below the name must not take the click as its own.
                            cx.stop_propagation();
                            let pop = InfoPop::Details {
                                key: info_key.clone(),
                                removing: false,
                            };
                            let anchor = this.trigger(&format!("machine-info:{info_key}"), window);
                            this.open_info(pop, anchor, window, cx);
                        }))
                        .child(self.track(format!("machine-info:{key}"))),
                    ),
            )
            // The way in: a picture of it and where it leads.
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .text_color(p.muted)
                    .child(Icon::new(route_icon).size_3().flex_none())
                    .child(
                        self.clipped(
                            cx,
                            format!("machine-address:{key}"),
                            address,
                            1,
                            open_note(),
                        )
                        .text_xs(),
                    ),
            )
            // The state, and right after it the terminal program (of a machine that answers; this build only knows
            // herdr-core). The column is narrow: the state word and the tag are both small, so that they share a line;
            // the tag wraps to the next line only when a long state word still leaves no room.
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_x_1()
                    .gap_y_1()
                    .items_center()
                    .child(
                        h_flex()
                            .gap_1()
                            .items_center()
                            .child(Icon::new(state_icon).size_3().text_color(state_colour))
                            .child(
                                self.clipped(
                                    cx,
                                    format!("machine-state:{key}"),
                                    state_text,
                                    1,
                                    open_note(),
                                )
                                // As small as the tag, so that the state word and the tag stay on one line.
                                .text_size(self.ui(10.0))
                                .text_color(state_colour),
                            )
                            .children(why_button),
                    )
                    .children(machine.connected().then(|| {
                        // The short name (`hc`, `dgrn`) keeps the card narrow; its hint gives the full name.
                        let tag_id = format!("machine-tag:{key}");
                        div()
                            .id(SharedString::from(tag_id.clone()))
                            .flex_none()
                            .px(self.ui(4.0))
                            .rounded_full()
                            .border_1()
                            .border_color(p.border)
                            .text_size(self.ui(10.0))
                            .text_color(p.muted)
                            .tip(self, cx, tag_id, SharedString::from(machine.mux_name()))
                            .child(machine.mux_tag())
                    })),
            )
            .child(
                self.clipped(cx, format!("machine-counts:{key}"), counts, 1, open_note())
                    .text_xs()
                    .text_color(p.muted),
            )
            // The agent dots, alone on the bottom: at most two rows, then one count per level (as on iOS).
            .children(dots)
    }

    /// The content of a machine card's pop window.
    ///
    /// # Parameters
    /// - `pop`: what to show.
    /// - `cx`: the view context (the button handlers).
    ///
    /// # Returns
    /// The content; empty when the machine is gone (the window closes it at the next frame).
    fn info_content(&self, pop: &InfoPop, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.palette;
        let key = match pop {
            InfoPop::Details { key, .. } | InfoPop::Why { key } | InfoPop::Rename { key } => key,
            // The windows of workspaces and panes are drawn by the workspaces column's own module.
            InfoPop::Space { .. } | InfoPop::Pane { .. } => return self.workspace_pop(pop, cx),
            // The pages of the two "new" windows are drawn by their own module.
            InfoPop::NewSpace { .. } | InfoPop::Menu { .. } => return self.new_pop(pop, cx),
            InfoPop::Group { .. }
            | InfoPop::GroupEdit
            | InfoPop::GroupDelete { .. }
            | InfoPop::GroupMachine => {
                return self.group_pop(pop, cx);
            }
            // The menu of a pane is drawn by the terminal column's module.
            InfoPop::PaneMenu { .. } => return self.pane_menu_pop(pop, cx),
            // The question about a missing program is drawn by the floating terminals' module.
            InfoPop::QuickInstall { .. } => return self.quick_install_pop(pop, cx),
        };
        let Some(machine) = self.model.machine(key) else {
            return div().into_any_element();
        };
        // The pages below draw their words with `selectable` (through `info_row` and `info_text_row` for the facts), so
        // that the person can select and copy any of them; there is no "Copy" button.
        let panel = v_flex().gap_3().p_4();
        match pop {
            // Handled above (their own modules draw them).
            InfoPop::Space { .. }
            | InfoPop::Pane { .. }
            | InfoPop::NewSpace { .. }
            | InfoPop::Menu { .. }
            | InfoPop::Group { .. }
            | InfoPop::GroupEdit
            | InfoPop::GroupDelete { .. }
            | InfoPop::GroupMachine
            | InfoPop::PaneMenu { .. }
            | InfoPop::QuickInstall { .. } => div().into_any_element(),
            InfoPop::Why { .. } => {
                // The core's own words come first, as they are; then the usual causes.
                let why = Some(machine.why().to_owned()).filter(|w| !w.is_empty());
                panel
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(selectable("why-title", t("offline.why"))),
                    )
                    .children(why.map(|why| {
                        div()
                            .text_color(p.blocked)
                            .child(selectable("why-reason", why))
                    }))
                    .child(
                        div()
                            .text_color(p.muted)
                            .child(selectable("why-asleep", t("offline.asleep"))),
                    )
                    .into_any_element()
            }
            InfoPop::Rename { .. } => {
                // The core's own name stays visible: it is what "use the core's name" gives back.
                let host = machine.name.clone();
                let save_key = key.clone();
                let host_key = key.clone();
                let back_key = key.clone();
                panel
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t("desktop.machines.edit.title")),
                    )
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(p.muted)
                                    .child(t("machines.rename.field")),
                            )
                            .children(self.rename_input.as_ref().map(Input::new)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(p.muted)
                            .child(t("machines.rename.hint")),
                    )
                    .child(
                        Button::new("machine-rename-host")
                            .outline()
                            .w_full()
                            .icon(IconName::Undo2)
                            .label(tf("machines.rename.useHost %@", &[&host]))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.store.set_machine_alias(&host_key, "");
                                this.flush_shared_layout(cx);
                                this.close_rename(&host_key, window, cx);
                            })),
                    )
                    // The mark of the machine in groups: one of a few emoji, or the automatic coloured circle.
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(p.muted)
                                    .child(t("machines.emoji.title")),
                            )
                            .child(self.emoji_picker(machine, cx))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(p.muted)
                                    .child(t("machines.emoji.hint")),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .justify_end()
                            .child(
                                Button::new("machine-rename-cancel")
                                    .label(t("common.cancel"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.close_rename(&back_key, window, cx);
                                    })),
                            )
                            .child(
                                Button::new("machine-rename-save")
                                    .primary()
                                    .label(t("machines.rename.save"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.save_rename(&save_key, window, cx);
                                    })),
                            ),
                    )
                    .into_any_element()
            }
            InfoPop::Details { removing: true, .. } => {
                // The machine is forgotten by its key.
                let forget_key = key.clone();
                let back = key.clone();
                let last_hidden = self.last_remote_hidden_core(&machine.id);
                let message = if let Some((_, kind)) = last_hidden {
                    let tag = version_note::program_tag(kind.backend_kind());
                    tf("desktop.machines.forget.lastRemote", &[&tag, &tag])
                } else if backend::kind_of(&machine.id) == BackendKind::Rex {
                    t("desktop.rex.forget.message")
                } else if let Some(host) = self.dgrn_core_card(&machine.id) {
                    let name =
                        version_note::program_name(dgrn_hosts::kind_of_id(&host).backend_kind());
                    tf("desktop.core.forget.message", &[&name])
                } else {
                    let name = version_note::program_name(backend::kind_of(&machine.id));
                    tf("desktop.machines.forget.message", &[&name])
                };
                let buttons = if let Some((_, kind)) = last_hidden {
                    let tag = version_note::program_tag(kind.backend_kind());
                    let keep_key = forget_key.clone();
                    h_flex()
                        .flex_wrap()
                        .gap_2()
                        .justify_end()
                        .child(
                            Button::new("machine-forget-cancel")
                                .label(t("common.cancel"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.info_pop = Some(InfoPop::Details {
                                        key: back.clone(),
                                        removing: false,
                                    });
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("machine-forget-keep-core")
                                .label(t("desktop.machines.forget.keepCore"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.close_pop(cx);
                                    this.remove_machine(
                                        keep_key.clone(),
                                        Some(HiddenCoreAfter::KeepDaemon),
                                        cx,
                                    );
                                })),
                        )
                        .child(
                            Button::new("machine-forget-stop-core")
                                .danger()
                                .label(tf("desktop.machines.forget.stopCore", &[&tag]))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.close_pop(cx);
                                    this.remove_machine(
                                        forget_key.clone(),
                                        Some(HiddenCoreAfter::StopDaemon),
                                        cx,
                                    );
                                })),
                        )
                } else {
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .child(
                            Button::new("machine-forget-cancel")
                                .label(t("common.cancel"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.info_pop = Some(InfoPop::Details {
                                        key: back.clone(),
                                        removing: false,
                                    });
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("machine-forget-confirm")
                                .danger()
                                .label(t("common.remove"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.close_pop(cx);
                                    this.remove_machine(forget_key.clone(), None, cx);
                                })),
                        )
                };
                panel
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t("machines.forget.confirm.title")),
                    )
                    // The sentence says who keeps the record: Dogr for a Rex server, Dogr for the card of a dogr-backend core,
                    // and the core that holds the machine for any other (herdr-core, or dogr-backend for a machine added
                    // into one; it used to say herdr-core for the latter, seen in the window on 2026-12-16).
                    .child(div().text_color(p.muted).child(message))
                    .child(buttons)
                    .into_any_element()
            }
            InfoPop::Details { .. } => {
                let (state_icon, state_text, state_colour) = self.machine_state(machine);
                // Every card describes itself, the cores of this computer too (a row without text is left out).
                let info = Some(machine);
                let mux = match info.map(|m| m.version_text()).filter(|v| !v.is_empty()) {
                    Some(version) => format!("{} {version}", machine.mux_name()),
                    None => machine.mux_name().to_owned(),
                };
                let counts = tf(
                    "machines.counts %lld %lld",
                    &[&machine.workspaces.len(), &machine.pane_count()],
                );
                // The state keeps its picture and colour, so only its word is a run of selectable text.
                let state = h_flex()
                    .gap_1()
                    .items_center()
                    .text_color(state_colour)
                    .child(Icon::new(state_icon).size_4())
                    .child(selectable("machine-state", state_text));
                let mut rows = vec![info_row(
                    p,
                    t("pane.details.status"),
                    state.into_any_element(),
                )];
                // What the other core calls itself and the address are words of the service: shown as they are.
                if let Some(info) = info.filter(|m| !m.host_name().is_empty()) {
                    rows.push(info_text_row(
                        p,
                        t("machine.details.host"),
                        info.host_name().to_owned(),
                    ));
                }
                rows.push(info_text_row(
                    p,
                    t("machine.details.connection"),
                    Self::machine_route(machine),
                ));
                if let Some(info) = info.filter(|m| !m.target().is_empty()) {
                    rows.push(info_text_row(
                        p,
                        t("machine.details.address"),
                        info.target().to_owned(),
                    ));
                }
                // "ADE Backend" is the desktop's own word for what runs the terminals (herdr-core or Rex); the shared iOS key
                // `machine.details.mux` ("Terminal program") is left as it is for the iOS table.
                rows.push(info_text_row(p, t("desktop.machines.details.backend"), mux));
                // The core's session: one computer can have several cards, one for each session of its core.
                let record = self
                    .dgrn_core_card(&machine.id)
                    .and_then(|id| self.core_hosts().into_iter().find(|host| host.id == id));
                if let Some(host) = &record {
                    rows.push(info_text_row(
                        p,
                        t("desktop.machines.details.session"),
                        host.session.clone(),
                    ));
                }
                // Every card can be removed, except the core a run is tied to (`DOGR_SESSION`: not in the person's list).
                let tied = record
                    .as_ref()
                    .is_some_and(|host| self.is_fixed_core(&host.id));
                let forget = (!tied).then(|| {
                    let key = key.clone();
                    Button::new("machine-forget")
                        .danger()
                        .label(t("machines.forget"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.info_pop = Some(InfoPop::Details {
                                key: key.clone(),
                                removing: true,
                            });
                            cx.notify();
                        }))
                });
                let rename_key = key.clone();
                panel
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            // The machine's mark (the picture it wears, or the automatic circle) stands left of its name.
                            .child(self.machine_badge(machine, DETAILS_MARK))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(selectable(
                                        "machine-title",
                                        self.machine_title(machine),
                                    )),
                            )
                            .child(
                                // One page edits both the name and the mark.
                                Button::new("machine-rename")
                                    .outline()
                                    .small()
                                    .icon(pencil_icon())
                                    .label(t("desktop.machines.edit"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_rename(rename_key.clone(), window, cx);
                                    })),
                            ),
                    )
                    .children(rows)
                    .child(
                        div()
                            .text_xs()
                            .text_color(p.muted)
                            .child(selectable("machine-counts", counts)),
                    )
                    .children(forget.map(|b| h_flex().justify_end().child(b)))
                    .into_any_element()
            }
        }
    }

    /// A centred hint for an empty column.
    ///
    /// # Parameters
    /// - `text`: the hint (a translated text).
    fn blank(&self, text: SharedString) -> AnyElement {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p_4()
            .text_center()
            .text_color(self.palette.muted)
            .child(text)
            .into_any_element()
    }
}

impl Render for DogrApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The interface scale is the window's rem size: every text size and spacing that is given in rem (the text
        // steps, the padding and gap steps, the toolkit's own controls) follows it. The terminal's text is not rem-based
        // and has its own size.
        let rem = px(BASE_REM * self.settings.ui_factor());
        if window.rem_size() != rem {
            window.set_rem_size(rem);
        }
        self.viewport = window.viewport_size();
        // The cards and rows drawn below offer the branch bar of the one the pointer is on; this frame starts with none.
        *self.bar.borrow_mut() = None;
        // Both the notification rules and the unseen marks treat the shown panes as looked at only while this window
        // is in front; a window in the background is not looked at.
        self.window_active = window.is_window_active();
        // Give the chosen terminal the keyboard once it exists; while the add panel is open its inputs keep it, and
        // while a picture is shown big it keeps it.
        // A pop window that was opened without a window at hand (the answer of a check) takes the keyboard now, so that
        // Esc closes it.
        if self.pop_focus_pending {
            window.focus(&self.pop_focus, cx);
            self.pop_focus_pending = false;
        }
        // The search panel and a pop window are never open together. A pop window that opens (its button was clicked
        // next to the find page, or the settings shortcut was used) takes the keyboard; the panel would stay open
        // without it and, once the pop window closed, keep the terminal from getting the keyboard back.
        if self.search.is_some() && self.pop_open() {
            self.close_search(cx);
        }
        // A find page that was asked for opens now, and its field takes the keyboard (so the terminal must not).
        self.open_pending_find(window, cx);
        // The pane the find page searches is gone for good: nothing is left to search, so the panel closes (the words
        // of that pane are forgotten just below).
        if self.find_pane_gone() {
            self.close_search(cx);
        }
        self.prune_finds();
        // A big picture preview opened from a clipboard attachment gives the keyboard back to the clipboard when it
        // closes. Clicking a terminal or workspace behind the modeless clipboard still uses `focus_pending` below.
        if self.clip_focus_pending
            && self.preview.is_none()
            && !self.pop_open()
            && self.refocus_clipboard(window, cx)
        {
            self.clip_focus_pending = false;
            self.focus_pending = false;
        }
        if self.focus_pending
            && self.preview.is_none()
            && !self.pop_open()
            && self.search.is_none()
            && let Some(view) = self.chosen_view()
        {
            let focus = view.read(cx).focus_handle().clone();
            window.focus(&focus, cx);
            self.focus_pending = false;
        }
        // A drag that ended outside every neighbour leaves nothing behind.
        if self.reorder_over.is_some() && !cx.has_active_drag() {
            self.reorder_over = None;
        }
        // The choice of a group follows the groups that exist now (one deleted, or a machine taken out of it).
        self.sync_group_selection();
        // What the person chose is kept for the next start.
        self.note_choice();
        self.note_last_pane();
        // A pop window of a machine that was removed (here or elsewhere) has nothing left to show.
        if let Some(pop) = &self.info_pop {
            let alive = match pop {
                InfoPop::Details { key, .. } | InfoPop::Why { key } | InfoPop::Rename { key } => {
                    self.model.machine(key).is_some()
                }
                other => self.pop_target_exists(other),
            };
            if !alive {
                self.info_pop = None;
                self.rename_input = None;
                self.new_form = None;
                self.group_form = None;
                self.focus_pending = true;
            }
        }
        // A pane that is drawn counts as seen only while this window is in front: a background window must not clear a
        // finished turn before the person brings the window back.
        if self.window_active {
            let shown = self.shown_panes();
            // Where only the commander tells of its agents, their finished turns are seen with it. Every frame, so that an
            // agent that ends while its commander is on the screen leaves no mark either.
            let through = self.commanders.seen_through(
                &self.model.world.machines,
                &shown,
                |machine, home| self.commander_tells_alone(machine, home),
            );
            for address in shown.iter().chain(&through) {
                self.unseen.see(address);
            }
        }
        // Every agent's dot is remembered for its fade, drawn or not. After the panes on show were seen and before any row
        // is drawn: what the frames before this one noted is what a fade starts from.
        self.note_pane_dots();
        // What this window shows is offered to the other windows (nothing happens unless a record is new).
        self.flush_seen(cx);
        // A divider that was dragged is written once the pointer is let go.
        if !cx.has_active_drag() {
            self.finish_divider_drag(cx);
        }
        // Keep the open modeless clipboard synced with the live viewport and chosen pane, and save finished drags.
        self.sync_clipboard(window, cx);
        self.sync_conversations(cx);
        let columns = layout::columns(
            f32::from(window.viewport_size().width),
            self.side_widths,
            self.folded,
        );
        self.column_px = (
            columns.machines.unwrap_or(0.0),
            columns.spaces.unwrap_or(0.0),
        );
        self.chrome_frame(columns.first(), window);
        self.remember_window_size(window, cx);
        // A folded machines column draws no buttons: forget where they were so a pop window does not point at the air.
        // (On macOS the gear is in the first column's title row, so it is always drawn there.)
        if columns.machines.is_none() {
            let mut anchors = self.anchors.borrow_mut();
            if !chrome_area::OWN_EDGE {
                anchors.remove(GEAR_KEY);
            }
            anchors.remove(ADD_KEY);
        }
        // Keys of cards and rows that are gone stay in the map until now; a long session must not grow it for ever.
        if self.anchors.borrow().len() > ANCHOR_LIMIT {
            self.anchors.borrow_mut().clear();
        }
        // A wait for the second pane of a swap ends when its tab or its panes are gone.
        self.settle_swap();
        self.settle_preview();
        self.look_at_sizes(cx);
        let p = self.palette.clone();
        div()
            .size_full()
            .relative()
            .key_context("DogrApp")
            // The link key (Cmd, Ctrl elsewhere) alone shows the links of the pane under the pointer, focused or not: that
            // pane is drawn again when the key goes down or up although nothing else changed.
            .on_modifiers_changed(cx.listener(|this, _: &ModifiersChangedEvent, _, cx| {
                for pane in this.panes.values() {
                    if pane.view.read(cx).hovered() {
                        pane.view.update(cx, |_, cx| cx.notify());
                    }
                }
            }))
            // Moving or edge-resizing the floating clipboard panel tracks across the whole window viewport.
            .on_drag_move(cx.listener(
                |this, event: &DragMoveEvent<crate::clip_panel::ClipMoveDrag>, window, cx| {
                    this.drag_clip_move(event.event.position, window, cx);
                },
            ))
            .on_drag_move(cx.listener(
                |this, event: &DragMoveEvent<clipboard_area::ClipResizeDrag>, window, cx| {
                    this.drag_clip_resize(event.drag(cx).0, event.event.position, window, cx);
                },
            ))
            // A press on an empty part of the top edge that moves drags the window (see `ui/chrome_area.rs`).
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, window, _| {
                this.drag_window(ev, window);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, _| this.drag_from = None),
            )
            // The end of a card or tab group being carried is taken here, not by the cards: the engine hands a drop to the
            // innermost element under the pointer only (see `ui/drag_area.rs`, `finish_reorder`).
            .on_drop(cx.listener(|this, carried: &Carried, _, cx| {
                this.finish_reorder(carried, cx);
            }))
            // A click anywhere that no pane takes (the panes take theirs while a swap waits) ends the swap's wait; the
            // click goes on to whatever it hit, as the wait only shows a hint and blocks nothing outside the panes.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    this.cancel_swap(cx);
                    this.clear_hover(cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    this.cancel_swap(cx);
                    this.clear_hover(cx);
                }),
            )
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| {
                let anchor = this.trigger(GEAR_KEY, window);
                this.open_settings(anchor, window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &clipboard_area::OpenClipboard, window, cx| {
                    this.toggle_clipboard(window, cx);
                }),
            )
            .on_action(cx.listener(|this, _: &search_area::OpenGoto, window, cx| {
                this.open_search(search_area::Page::Goto, window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &search_area::OpenCommands, window, cx| {
                    this.open_search(search_area::Page::Commands, window, cx);
                }),
            )
            .on_action(cx.listener(|this, _: &search_area::OpenFind, window, cx| {
                this.open_search(search_area::Page::Find, window, cx);
            }))
            .on_action(cx.listener(|this, _: &FontLarger, window, cx| {
                this.set_font_size(this.settings.font_size + 1.0, cx);
                this.refresh_settings(window, cx);
            }))
            .on_action(cx.listener(|this, _: &FontSmaller, window, cx| {
                this.set_font_size(this.settings.font_size - 1.0, cx);
                this.refresh_settings(window, cx);
            }))
            .on_action(cx.listener(|this, _: &FontReset, window, cx| {
                this.set_font_size(settings::DEFAULT_FONT_SIZE, cx);
                this.refresh_settings(window, cx);
            }))
            .bg(p.canvas)
            .text_color(p.foreground)
            .text_sm()
            .child(self.columns_view(&columns, window, cx))
            // The clipboard panel lies under the big picture, which it opens.
            .children(self.clipboard_view(window, cx))
            .children(self.preview_view(window, cx))
            .children(self.swap_hint())
            .children(self.branch_bar())
            .children(self.toasts(cx))
            .children(self.search_view(cx))
            .children(self.hover_hint())
            .children(self.pop_window(cx))
    }
}

#[cfg(test)]
mod tests {
    // Named imports, not `super::*`: the glob would bring in gpui's own `test` macro and shadow `#[test]`.
    use super::{
        InfoPop, MenuPage, Page, add_opens_by_itself, core_host_key, info_pop_is_centered,
        launch_is_on_this_computer, launch_is_remote, launch_target,
    };
    use crate::testing as t;
    use crate::world_view::MachineView as _;
    use dogr_shell::{ConnectionId, LinkState};

    /// The add panel opens by itself on a first start only: any core or any Rex server on the list means there is
    /// something to show.
    #[test]
    fn the_add_panel_opens_by_itself_only_when_there_is_nothing_to_show() {
        assert!(add_opens_by_itself(0, 0));
        assert!(!add_opens_by_itself(1, 0));
        assert!(!add_opens_by_itself(0, 1));
        assert!(!add_opens_by_itself(2, 3));
    }

    #[test]
    fn pop_windows_are_centred_by_what_they_ask() {
        let (machine, space) = ("m".to_owned(), "s".to_owned());
        let space_page = |page| InfoPop::Space {
            machine: machine.clone(),
            space: space.clone(),
            page,
        };
        let menu = |page| InfoPop::Menu {
            machine: machine.clone(),
            space: space.clone(),
            page,
        };
        // Forms and "remove it?" questions are dialogs in the middle.
        assert!(info_pop_is_centered(Some(&InfoPop::NewSpace {
            machine: machine.clone()
        })));
        assert!(info_pop_is_centered(Some(&menu(MenuPage::Create))));
        assert!(info_pop_is_centered(Some(&menu(MenuPage::Open))));
        assert!(info_pop_is_centered(Some(&InfoPop::Details {
            key: machine.clone(),
            removing: true,
        })));
        assert!(info_pop_is_centered(Some(&space_page(Page::Remove))));
        assert!(info_pop_is_centered(Some(&space_page(Page::Missing))));
        // The page that changes a workspace's folder is a form.
        assert!(info_pop_is_centered(Some(&space_page(Page::Folder))));
        // A pane is closed at once, so its windows keep the arrow.
        assert!(!info_pop_is_centered(Some(&InfoPop::Pane {
            address: "a".to_owned(),
            page: Page::Details,
        })));
        // The group's form and its "delete it?" question are dialogs too; its details keep the arrow.
        assert!(info_pop_is_centered(Some(&InfoPop::GroupEdit)));
        // The question about a missing program is a dialog too.
        assert!(info_pop_is_centered(Some(&InfoPop::QuickInstall {
            index: 0,
            machine: machine.clone(),
        })));
        assert!(info_pop_is_centered(Some(&InfoPop::GroupDelete {
            id: "g1".to_owned()
        })));
        assert!(!info_pop_is_centered(Some(&InfoPop::Group {
            id: "g1".to_owned()
        })));
        // The machine picker of a merged list is a short list under its plus.
        assert!(!info_pop_is_centered(Some(&InfoPop::GroupMachine)));
        // Quick actions and explanations keep their arrow.
        assert!(!info_pop_is_centered(Some(&menu(MenuPage::Start))));
        assert!(!info_pop_is_centered(Some(&InfoPop::Details {
            key: machine.clone(),
            removing: false,
        })));
        assert!(!info_pop_is_centered(Some(&space_page(Page::Details))));
        assert!(!info_pop_is_centered(Some(&space_page(Page::Rename))));
        assert!(!info_pop_is_centered(Some(&InfoPop::Why {
            key: machine.clone()
        })));
        assert!(!info_pop_is_centered(Some(&InfoPop::Rename {
            key: machine.clone()
        })));
        assert!(!info_pop_is_centered(Some(&InfoPop::PaneMenu {
            address: "a".to_owned()
        })));
        assert!(!info_pop_is_centered(None));
    }

    #[test]
    fn a_launch_without_a_machine_goes_to_this_computer() {
        let world = t::world(vec![
            t::machine("this", vec![]),
            t::machine_on("box", vec![]),
        ]);
        assert_eq!(launch_target(&world, ""), Some(t::machine_id("this")));
        // A key names its own machine, also one that is not this computer.
        assert_eq!(
            launch_target(&world, &t::machine_key("box")),
            Some(t::machine_id("box"))
        );
    }

    /// The shell and the OS of a launch follow the machine, not whether its key is empty (the computer's key is not).
    // TEST:ui::tests[a_launch_is_remote_unless_it_is_for_this_computer]
    #[test]
    fn a_launch_is_remote_unless_it_is_for_this_computer() {
        let world = t::world(vec![
            t::machine("this", vec![]),
            t::machine_on("box", vec![]),
        ]);
        // The computer's own key is not empty, and it is still this computer.
        assert_ne!(t::machine_key("this"), "");
        assert!(!launch_is_remote(&world, &t::machine_key("this")));
        assert!(!launch_is_remote(&world, ""));
        assert!(launch_is_remote(&world, &t::machine_key("box")));
        // A machine that is not known is not assumed to have this computer's shell.
        assert!(launch_is_remote(&world, &t::machine_key("gone")));
    }

    #[test]
    fn a_launch_on_a_machine_that_is_gone_finds_nothing() {
        let world = t::world(vec![t::machine("this", vec![])]);
        assert_eq!(launch_target(&world, &t::machine_key("box")), None);
        // A world with no machine at all has no "this computer" either.
        assert_eq!(launch_target(&t::world(vec![]), ""), None);
    }

    /// A terminal opened for a core runs on that core's own host machine (and still counts as local for `PATH`),
    /// instead of jumping to herdr-core when both are connected.
    // TEST:ui[core_host_key, launch_is_on_this_computer]
    #[test]
    fn a_core_terminal_launches_on_its_own_host_machine() {
        let herdr = t::machine("this", vec![]);
        let mut dgrn = t::machine("here", vec![]);
        dgrn.id.connection = ConnectionId::new("dgrn-abc");
        let mut remote_on_dgrn = t::machine_on("vps", vec![]);
        remote_on_dgrn.id.connection = ConnectionId::new("dgrn-abc");
        let dgrn_key = dgrn.key();
        let herdr_key = herdr.key();
        let remote_key = remote_on_dgrn.key();

        let world = t::world(vec![herdr, dgrn, remote_on_dgrn]);
        assert_eq!(core_host_key(&world, "abc"), dgrn_key);
        assert_eq!(core_host_key(&world, "local-core"), herdr_key);
        // Only the core's host machine is treated as local; a remote machine on the same core stays remote.
        assert!(launch_is_on_this_computer(&world, &dgrn_key));
        assert!(launch_is_on_this_computer(&world, &herdr_key));
        assert!(!launch_is_on_this_computer(&world, &remote_key));

        // If that core is disconnected, `core_host_key` returns empty so `launch_target` can fall back.
        let mut offline_dgrn = t::machine("here", vec![]);
        offline_dgrn.id.connection = ConnectionId::new("dgrn-abc");
        offline_dgrn.link = LinkState::Unreachable;
        let fallback_world = t::world(vec![t::machine("this", vec![]), offline_dgrn]);
        assert_eq!(core_host_key(&fallback_world, "abc"), "");
    }

    /// Both forget-message keys substitute the backend name cleanly in all twelve languages.
    #[test]
    fn forget_messages_name_each_core_in_twelve_languages() {
        for key in [
            "desktop.core.forget.message",
            "desktop.machines.forget.message",
        ] {
            for name in ["herdr-core", "dogr-backend"] {
                let rows = crate::i18n::twelve_texts_with(key, &[&name])
                    .unwrap_or_else(|why| panic!("{key}: {why}"));
                for (lang, text) in rows {
                    assert!(text.contains(name), "{lang} ({key}): {text:?}");
                }
            }
        }
    }
}
