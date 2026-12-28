//! One terminal on screen as a GPUI view: draws the screen of a program (`vt::Vt`), and turns keys, the mouse
//! wheel, mouse buttons, selection drags, copy and paste and input-method composition into what the program
//! or the screen should get.
//!
//! The view does not know how bytes travel: it talks to the program through [`TerminalIo`], which the app
//! implements (for example over a herdr-core connection). That keeps this crate free of the network and lets
//! a test use a recording stand-in.
//!
//! DOGR: the event logic follows herdr-app `src/terminal.rs` at 2d1464e (Apache-2.0, see NOTICE): wheel
//! (`scroll`), mouse buttons (`mouse`), selection with edge auto-scroll (`start_selection`), input method
//! (`impl EntityInputHandler`), search (`find_set` and the others, with the highlights drawn by `paint_frame`; the bar
//! with its text field is the app's), links (holding Cmd, Ctrl elsewhere, underlines the web address or the file under the
//! pointer and a click opens it: `refresh_link`, `link_at`, `left_down`). Left out for now: the context menu, middle-click
//! paste. Where the code differs, it is written for `gpui-fast`'s
//! public API and for one view per `Entity` instead of herdr-app's shared `Rc<RefCell<Grid>>`.
use crate::backlog::{self, Backlog};
use crate::cell_metrics::{
    CellMetrics, bottom_gap, fit_row_height_leaving, leaves_bottom_gap, measure,
};
use crate::fonts;
use crate::history::{
    self, Cancel, Coverage, Cursor, Failure, Found, HistorySelection, HistorySource, Outcome,
    Query, SearchOutcome, Spot, State as HistoryState, Window as HistoryWindow, spot_at,
};
use crate::images::{DrawnImage, ImageCache, Whole, picture_at};
use crate::input::{
    Composition, GridSize, Shortcut, link_key, mouse_mods, scroll_delta_steps, scroll_mouse_bytes,
    selection_scroll_lines, shortcut, track_mouse_button,
};
use crate::keys::key_bytes;
use crate::links::{self, Target};
use crate::paint::{
    GridFont, hsla_of, paint_frame, paint_link_underlines, paint_marked, paint_wait,
};
use crate::paste::{self, Clip, Refusal, Upload};
use crate::pattern;
use crate::pictures::Decoded;
use crate::read_pictures::{self, PictureSource, ReadPictures};
use crate::scrollbar;
use crate::settle::{self, Settle, Step};
use crate::vt::{Compression, Frame, LinkScan, Rgb, Select, Spans, Theme, Vt, theme};
use ghostty_sys::*;
use gpui_kit::*;
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
/// How the view reaches its program: the app's side of the terminal channel.
///
/// Every method is cheap and non-blocking (the app queues the bytes), because the view calls them from event
/// handlers.
pub trait TerminalIo {
    /// Bytes the user typed, pasted or sent by the mouse: they go to the program's input.
    ///
    /// # Parameters
    /// - `bytes`: what to send.
    fn input(&self, bytes: &[u8]);
    /// The screen's own answers to the program's queries (cursor position, colours, ...): sent to the program
    /// but not counted as user typing.
    ///
    /// # Parameters
    /// - `bytes`: the reply bytes.
    fn automatic_input(&self, bytes: &[u8]);
    /// Tells the sender that `n` bytes of output were taken, so it may send more (flow control).
    ///
    /// # Parameters
    /// - `n`: how many bytes were consumed.
    fn credit(&self, n: usize);
    /// The program's screen is now this many columns and rows.
    ///
    /// # Parameters
    /// - `cols`, `rows`: the new size in cells.
    fn resize(&self, cols: u16, rows: u16);
    /// The view gained or lost the keyboard focus (and so does the whole window when it is activated or put
    /// behind another one). It is news for a program that asked for focus reports, not a claim of the size
    /// ([`TerminalIo::claim_size`]). The default does nothing.
    ///
    /// # Parameters
    /// - `focused`: true when the view has the focus now.
    fn focus(&self, focused: bool) {
        let _ = focused;
    }
    /// The person asks for this view's size to be the program's (a click on the screen, or the note that says another
    /// window has it): a program whose size has an explicit owner (Rex) makes this view the owner here. The view calls it
    /// right before it tells the grid with [`TerminalIo::resize`]. The default does nothing (herdr-core follows the
    /// window that was active last and has no owner to claim).
    fn claim_size(&self) {}
    /// One cell is now this many device pixels. The view calls it before [`TerminalIo::resize`] whenever the cell
    /// changes (first paint, font size, moving to a screen with another scale), so a program that asks how big a
    /// cell is (to size a picture) gets the answer of this screen. The default does nothing.
    ///
    /// # Parameters
    /// - `width`, `height`: the cell in device pixels (at least 1).
    fn cell_size(&self, width: u32, height: u32) {
        let _ = (width, height);
    }
    /// The screen has these colours now, so a program that asks for the terminal's colours (to fit a light or a dark
    /// screen) gets the ones it is drawn with. The view calls it whenever it gets a theme. The default does nothing.
    ///
    /// # Parameters
    /// - `fg`, `bg`, `cursor`: the colours of plain text, of the page and of the cursor.
    fn colours(&self, fg: Rgb, bg: Rgb, cursor: Rgb) {
        let _ = (fg, bg, cursor);
    }
    /// How a file gets to the machine the program runs on, when that is not this computer: a pasted file or
    /// picture is sent there first and its path there is pasted ([`paste`]). The default is `None`: the program
    /// runs here and a local path means the same to it.
    ///
    /// # Returns
    /// The sender, or `None` when the program runs on this computer.
    fn uploader(&self) -> Option<Upload> {
        None
    }
}

/// One cell in device pixels: what the program and the screen state are told, so pictures, pixel mouse reports and
/// size queries are in the screen's real pixels (as Ghostty does).
///
/// # Parameters
/// - `cell`: the cell in logical pixels.
/// - `scale`: device pixels per logical pixel.
///
/// # Returns
/// `(width, height)` in device pixels, each at least 1.
// TEST:view::tests[the_cell_is_told_in_device_pixels]
pub fn device_cell(cell: Size<Pixels>, scale: f32) -> (u32, u32) {
    let device = |v: Pixels| (f32::from(v) * scale).round().max(1.0) as u32;
    (device(cell.width), device(cell.height))
}
/// A click on a picture the program drew (the program does not track the mouse): the view says so and leaves what to
/// show to the app, which owns the layers over the window.
///
/// Subscribe to it with `cx.subscribe(&view, ..)`.
// TEST:images::tests[a_click_hits_the_topmost_picture_over_the_text]
#[derive(Clone)]
pub struct PictureClicked {
    /// The uploaded pixels of the picture, as drawn (cropped to the part that is visible, at the size it has on the
    /// screen): what to show until the real picture is loaded.
    pub image: Arc<RenderImage>,
    /// The real picture, whole (see [`Whole::load`]).
    pub whole: Whole,
    /// Device pixels per logical pixel on the screen the click was on.
    pub scale: f32,
}
impl EventEmitter<PictureClicked> for TerminalView {}

/// The view copied text to the clipboard (a finished mouse selection with copy-on-select, or Cmd+C / Ctrl+Shift+C).
/// The app shows a short note on the pane.
// TEST:view::tests[the_terminal_keeps_tab_and_shift_tab_for_the_program]; checked in a real window (docs/design.md, "Keys and copying")
#[derive(Clone, Copy)]
pub struct Copied;
impl EventEmitter<Copied> for TerminalView {}

/// A copy of text the view does not hold (a selection that reaches rows of the backend's stored history outside the
/// shown window) could not be done. The clipboard is left as it was; the app shows a short note on the pane.
// TEST:history::tests[a_selection_is_clipped_to_the_rows_of_a_window]; checked in a real window (docs/design.md, "Step 2, a selection beyond the window")
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyNote {
    /// The text is over the backend's limit (8 MB).
    TooBig,
    /// The backend could not read the text.
    Failed,
}
impl EventEmitter<CopyNote> for TerminalView {}

/// News about a paste of files, folders or a picture that the pane should show for a moment. The pasting itself
/// has happened (or not) when this comes; the view never shows text.
// TEST:paste::tests[a_path_with_a_control_character_is_refused]; checked in a real window (docs/design.md, "Pasting files and pictures")
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasteNote {
    /// Files are being sent to the program's machine and it is taking a while (more than a second).
    Sending,
    /// The sending is over, whatever came of it.
    Done,
    /// Something was not pasted, for this reason.
    Refused(Refusal),
}
impl EventEmitter<PasteNote> for TerminalView {}

/// Sent when the person presses the find key (Cmd+F, or Ctrl+Shift+F off macOS) while the terminal has the keyboard:
/// the app shows its find page for this terminal and calls [`TerminalView::find_set`].
// TEST:input::tests[shortcuts_follow_the_system]
pub struct FindRequested;
impl EventEmitter<FindRequested> for TerminalView {}

/// Sent when the view gained the keyboard focus, also because its window came to the front. The app decides whether the
/// program hears of it ([`TerminalView::tell_focus`]): herdr-core counts a gained focus as being active and would give this
/// window the size of a terminal that another window is using.
pub struct FocusGained;
impl EventEmitter<FocusGained> for TerminalView {}

/// Sent when what the find page shows changed: the count of matches grew, the selected match moved or the search
/// finished. The app draws the bar's count again.
pub struct FindChanged;
impl EventEmitter<FindChanged> for TerminalView {}

/// Sent when the person clicks a link the app put into the text for itself (see [`TerminalView::set_own_links`]): its whole
/// address.
pub struct OwnLinkClicked(pub String);
impl EventEmitter<OwnLinkClicked> for TerminalView {}

/// Why a search shows nothing although words are typed, besides "no match": the app says it in its own words.
// TEST: none; checked in a real window against a scratch dogr-backend
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FindProblem {
    /// The typed text is not a regular expression (a syntax error, or a program over the size limit).
    BadPattern,
    /// The search of a regular expression could not be done: the backend refused the pattern or failed to read.
    Failed,
}

/// The pause between two bounded search steps while the search has not finished (about two frames).
const FIND_BUSY: Duration = Duration::from_millis(33);
/// The pause between two looks at a finished search (new output may add matches).
const FIND_IDLE: Duration = Duration::from_millis(200);

/// A search of the backend's whole history that is going on beside the live screen's own search (see
/// [`TerminalView::find_set`]).
struct RemoteFind {
    /// The matches read so far; the find page lists and steps through these.
    found: Found,
    /// Set when this search is replaced or closed, so the backend stops reading for it.
    cancel: Cancel,
    /// Which search this is: a page that comes back for an older one is thrown away.
    generation: u64,
    /// The width the rows of the matches were counted at; another width needs a new search.
    cols: u16,
    /// The task that asks for page after page; dropped with the search.
    _task: Task<()>,
}

/// The key context of the terminal's element: key bindings written for it win over the ones of the window around it.
pub const KEY_CONTEXT: &str = "Terminal";

/// Keeps the keys that belong to the program away from the toolkit's window bindings.
///
/// The toolkit's window root binds Tab and Shift+Tab (move the keyboard focus on) and, where Ctrl+C is not the
/// system's copy key, Ctrl+C (copy the toolkit's own selected text). A key binding is dispatched before the
/// element's key listener, and the root's action ends the key, so a program in a terminal never saw Tab or
/// Shift+Tab (no completion in a shell, no mode switch in Pi). `NoAction` bound in [`KEY_CONTEXT`] is deeper than
/// the root's context, so it cancels those bindings while the terminal has the keyboard, and the key reaches
/// [`TerminalView`]'s own key handler. Call it once at start, after `gpui_kit::init`.
///
/// # Parameters
/// - `cx`: the application context the bindings are added to.
// TEST:view::tests[the_terminal_keeps_tab_and_shift_tab_for_the_program]
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys(terminal_bindings());
}

/// The bindings [`bind_keys`] adds (a function of its own so a test can build a keymap from them).
fn terminal_bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("tab", NoAction, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-tab", NoAction, Some(KEY_CONTEXT)),
        // Where Ctrl+C is the copy key of the toolkit it would end the program's interrupt; it is harmless where
        // the toolkit does not bind it (macOS uses Cmd+C, which the view handles itself).
        KeyBinding::new("ctrl-c", NoAction, Some(KEY_CONTEXT)),
    ]
}

/// How long the screen's output and scrolling must rest before the scrollback is compressed (libghostty 1.0.2 packs
/// the history pages that are not on screen; the text reads the same afterwards).
const COMPRESS_IDLE: Duration = Duration::from_secs(2);
/// The pause between two bounded compression steps, so the view stays responsive while a long history is packed.
const COMPRESS_STEP: Duration = Duration::from_millis(20);

/// How long the window's size must rest before the program is told the new grid. A drag of the window's border changes
/// the size many times a second, and a program such as Pi redraws everything, pictures included (ten megabytes and
/// more), at every size it is told. Our own screen waits for the same moment and keeps its arrangement meanwhile
/// (see [`crate::settle`]), so the program's redraw and the new arrangement appear together.
const RESIZE_REST: Duration = Duration::from_millis(150);

/// How often the view looks again while the mouse button is held and a size waits (the release is not an event
/// the view receives when the window frame owns the drag).
const HELD_LOOK: Duration = Duration::from_millis(40);

/// What the program was told about the screen's size, and what waits to be told once the size has rested.
// TEST:view::tests[the_program_is_told_the_size_once_it_rests, a_size_that_goes_back_is_not_told, the_first_size_and_a_new_cell_are_told_at_once]
#[derive(Debug)]
struct SizeToProgram {
    /// The grid the program last got.
    told: (u16, u16),
    /// The grid the screen has now, when the program has not got it yet, and when it was last changed.
    waiting: Option<((u16, u16), Instant)>,
}

/// The answer of [`SizeToProgram::due`].
#[derive(Debug, PartialEq, Eq)]
enum Rest {
    /// Nothing waits.
    Nothing,
    /// The size has not rested long enough, or the mouse button is still held: look again after this long.
    Wait(Duration),
    /// The size has rested: tell the program this grid.
    Tell((u16, u16)),
}

impl SizeToProgram {
    /// # Parameters
    /// - `told`: the grid the program was started with.
    fn new(told: (u16, u16)) -> Self {
        Self {
            told,
            waiting: None,
        }
    }

    /// The screen takes a new grid.
    ///
    /// # Parameters
    /// - `grid`: columns and rows the window now has room for.
    /// - `now`: the time of the change.
    /// - `at_once`: tell the program now (the first size, and a new cell: a font change); otherwise it is told when
    ///   the size has rested.
    ///
    /// # Returns
    /// The grid to tell the program now, if any.
    fn change(&mut self, grid: (u16, u16), now: Instant, at_once: bool) -> Option<(u16, u16)> {
        if at_once {
            self.told = grid;
            self.waiting = None;
            return Some(grid);
        }
        // Back at the size the program has: there is nothing to tell any more.
        self.waiting = (grid != self.told).then_some((grid, now));
        None
    }

    /// Asks whether the size has rested.
    ///
    /// # Parameters
    /// - `now`: the time of asking.
    /// - `held`: the primary mouse button is down. A window border that is being dragged pauses now and then, and
    ///   every pause longer than [`RESIZE_REST`] would tell the program a size the person is still changing, so
    ///   nothing is told while the button is held; the rest is counted again from the release.
    fn due(&mut self, now: Instant, held: bool) -> Rest {
        let Some((grid, since)) = self.waiting else {
            return Rest::Nothing;
        };
        if held {
            // The release is not seen as an event here: look again soon, and count the rest from that moment.
            self.waiting = Some((grid, now));
            return Rest::Wait(HELD_LOOK);
        }
        let quiet = now.saturating_duration_since(since);
        if quiet < RESIZE_REST {
            return Rest::Wait(RESIZE_REST - quiet);
        }
        self.told = grid;
        self.waiting = None;
        Rest::Tell(grid)
    }

    /// The program was told this grid some other way (a click makes the window the leader of a shared program).
    /// A different size that waits for the window to rest still waits.
    ///
    /// # Parameters
    /// - `grid`: what the program got.
    fn told_now(&mut self, grid: (u16, u16)) {
        self.told = grid;
        if self.waiting.is_some_and(|(wanted, _)| wanted == grid) {
            self.waiting = None;
        }
    }
}

/// One tick of the idle compression of the scrollback.
///
/// The tick compares libghostty's activity token with the one it saw last time: when it changed (output arrived, the
/// history was scrolled) the idle delay starts again; when it did not, one bounded compression step runs.
///
/// # Parameters
/// - `vt`: the screen whose scrollback is packed.
/// - `seen`: the activity token seen at the previous tick (`None` before the first tick); updated here.
///
/// # Returns
/// How long to wait before the next tick, or `None` when the pass is finished (or compression is unsupported here)
/// and nothing is to be done until the screen changes again.
// TEST:view::tests[the_idle_compression_waits_for_a_quiet_screen_and_then_finishes]
fn compress_tick(vt: &mut Vt, seen: &mut Option<u64>) -> Option<Duration> {
    let token = vt.compression_activity();
    if *seen != Some(token) {
        *seen = Some(token);
        return Some(COMPRESS_IDLE);
    }
    match vt.compress(false) {
        Compression::Pending => Some(COMPRESS_STEP),
        Compression::Complete | Compression::Unsupported => None,
    }
}

/// How far (in logical pixels, in each direction) a press on the block of a `read` line may move before its release
/// and still be a click; further is a drag that selects text.
const CLICK_SLOP: f32 = 4.0;

/// The space between the larger picture of a hovered `read` line and the edge of its card, in logical pixels.
const HOVER_CARD_MARGIN: f32 = 3.0;

/// The corner radius of that card, in logical pixels.
const HOVER_CARD_RADIUS: f32 = 4.0;

/// How strong the text colour is in the card's edge line (0 to 1).
const HOVER_CARD_EDGE: f32 = 0.3;

/// The width of the strip at the right edge of the view that takes the scroll bar's clicks, in logical pixels
/// (the margin of the screen is as wide, so no text lies under it).
const BAR_WIDTH: f32 = 10.0;
/// The thumb's width at rest, in logical pixels.
const BAR_THUMB: f32 = 4.0;
/// The thumb's width while the pointer rests on the bar or holds the thumb, in logical pixels.
const BAR_THUMB_STRONG: f32 = 6.0;
/// The gap between the thumb and the view's right edge, in logical pixels.
const BAR_INSET: f32 = 2.0;
/// How strongly the thumb shows at rest: the text colour at this opacity.
const BAR_ALPHA: f32 = 0.3;
/// How strongly the thumb shows while it is hovered or dragged.
const BAR_STRONG_ALPHA: f32 = 0.55;

/// The size of the round "jump to the newest output" button at the bottom centre of the view, in logical pixels.
const JUMP_SIZE: f32 = 28.0;
/// The distance between that button and the bottom edge of the view, in logical pixels.
const JUMP_BOTTOM: f32 = 14.0;
/// How strongly the button's fill shows (the page colour at this opacity), so the text under it stays faintly readable.
const JUMP_FILL_ALPHA: f32 = 0.88;
/// How strongly the button's edge and arrow show at rest: the text colour at this opacity.
const JUMP_LINE_ALPHA: f32 = 0.55;
/// The same while the pointer rests on the button.
const JUMP_LINE_STRONG_ALPHA: f32 = 0.95;

/// A screen as it was painted: the cells and the pictures over them. The view keeps the last one, and shows it
/// unchanged while the program redraws for a new size (see [`crate::settle`]).
#[derive(Clone)]
struct Painted {
    /// The cells.
    frame: Rc<Frame>,
    /// The pictures, placed for the cells of `frame`.
    pictures: Vec<DrawnImage>,
}

/// The GPUI view of one terminal. Put it in an `Entity` and give it output with [`TerminalView::feed`].
pub struct TerminalView {
    /// The screen state of the program. Public so an app can read the frame (tests, status line).
    pub vt: Vt,
    /// The way to the program.
    io: Rc<dyn TerminalIo>,
    /// Keyboard focus of the view.
    focus: FocusHandle,
    /// The listeners that tell the program when the focus comes and goes (see [`TerminalIo::focus`]). They need the
    /// window, which the constructor does not have, so the first frame makes them; empty until then.
    focus_listeners: Vec<Subscription>,
    /// The font the screen is drawn with.
    font: GridFont,
    /// Space around the screen, in logical pixels, at the top, left and right. The bottom has none: the rows reach
    /// the bottom edge of the view (see `fit_row_height`).
    padding: Pixels,
    /// The page colour behind the screen.
    background: Hsla,
    /// The cell of the font as measured on the first paint: what the number of columns and rows and the cell the
    /// program is told come from. It never depends on the size of the view.
    measured: Option<CellMetrics>,
    /// The cell the screen is drawn and hit-tested with: `measured`, with the row height stretched a little so that
    /// the rows fill the view down to its bottom edge. Set at every paint (`None` until the first one).
    metrics: Option<CellMetrics>,
    /// Columns and rows the program was told it has.
    grid: (u16, u16),
    /// Where the first cell's top-left corner is in the window (set at every paint).
    origin: Point<Pixels>,
    /// Device pixels per logical pixel (set at every paint).
    scale: f32,
    /// The cell in device pixels the screen state and the program were last told (0 until the first paint).
    cell_device: (u32, u32),
    /// What the program was told about the grid; a new grid waits here until the window's size has rested.
    size: SizeToProgram,
    /// The timer that tells the program the grid once it has rested (replaced at every change).
    size_task: Option<Task<()>>,
    /// The wait for the program's redraw after it was told a new grid; while it lasts `frozen` is on show.
    settle: Option<Settle>,
    /// The task that ends `settle` and lights the blocks of the waiting mark (dropped with it).
    settle_task: Option<Task<()>>,
    /// Whether the program wrote anything during the last wait (`None` before there was one): a program that
    /// ignored the last size is not waited for long the next time (see [`settle::patience`]).
    answers: Option<bool>,
    /// The screen kept on show while `settle` waits: how it looked before the program was told the new grid. A
    /// second grid told before the first redraw is in keeps the first picture, so a half-drawn screen never shows.
    frozen: Option<Painted>,
    /// The last screen painted live: what `frozen` becomes when the program is told a new grid.
    last_drawn: Option<Painted>,
    /// The theme's text colour (the dim blocks of the waiting mark).
    ink: Hsla,
    /// The theme's cursor colour (the lit block of the waiting mark).
    accent: Hsla,
    /// Output that has arrived and is not on the screen yet (see [`crate::backlog`]).
    backlog: Backlog,
    /// Whether `drain_task` is going: it feeds the backlog turn by turn while a flood of output lasts.
    draining: bool,
    /// The task that gives the waiting output to the screen a slice at a time (ends when the backlog is empty).
    drain_task: Option<Task<()>>,
    /// The timer that wakes the view if synchronized output stays open past `render_hold_deadline`.
    hold_task: Option<Task<()>>,
    /// The kitty graphics pictures that are uploaded for drawing.
    images: ImageCache,
    /// The pictures of the last frame (what a click is tested against).
    pictures: Vec<DrawnImage>,
    /// The size of the area the screen was last painted in.
    area: Size<Pixels>,
    /// How far below the thumb's top the pointer holds the scroll bar's thumb while it is dragged, if it is.
    bar_drag: Option<f32>,
    /// Whether the pointer rests on the scroll bar (the thumb is then drawn stronger).
    bar_hover: bool,
    /// Whether the pointer came to rest on the bar while the thumb was in sight: it then stays in sight as long as
    /// the pointer rests there (as the lists' bars do).
    bar_held: bool,
    /// When the history last moved (wheel, drag of the thumb, selection scrolling); the thumb shows only for a
    /// few seconds after that, see [`scrollbar::shown`]. `None` until the history first moves.
    bar_seen: Option<Instant>,
    /// The timer that wakes the view when the thumb starts to fade (replaced at every scroll).
    bar_timer: Option<Task<()>>,
    /// The task that compresses the scrollback once the screen has been quiet (see [`compress_tick`]).
    compress_task: Option<Task<()>>,
    /// Whether `compress_task` is still going (it ends when a pass is finished and starts again at the next change).
    compress_running: bool,
    /// Whether this platform can compress scrollback at all (cleared at the first "unsupported" answer).
    compress_supported: bool,
    /// The user's scroll speed factor (1.0 = as Ghostty).
    pub scroll_speed: f32,
    /// Copy a mouse selection to the clipboard as soon as the button is released (on by default, as in herdr-app; the
    /// app shows a short "Copied" note when it happens).
    pub copy_on_select: bool,
    /// Treat plain Ctrl+V as a paste rather than a program key; off unless the app opts in on a non-Mac platform.
    pub ctrl_v_pastes: bool,
    /// The part of a scroll step left over between wheel and touchpad events.
    scrolled: Point<f32>,
    /// Mouse buttons that went down in this view and are still down.
    buttons_down: Vec<MouseButton>,
    /// Another window has set the program's size (the app tells it at every frame, [`TerminalView::set_size_elsewhere`]).
    size_elsewhere: bool,
    /// A selection drag is running.
    selecting: bool,
    /// Where the pointer was last seen during a selection drag (the auto-scroll timer reads it).
    selection_pointer: Point<Pixels>,
    /// The timer that scrolls while a selection drag is outside the screen; dropped when the drag ends.
    selection_scroll: Option<Task<()>>,
    /// What an input method is composing.
    composition: Composition,
    /// The cursor's cell in the window (where an input method puts its candidate list).
    cursor_at: Option<Bounds<Pixels>>,
    /// Frames painted so far.
    painted: u64,
    /// Whether the app's find page is open for this terminal (the screen then draws the matches and the search task
    /// goes on).
    find_open: bool,
    /// A step to the next (`false`) or previous (`true`) match that waits for the search to finish indexing.
    find_queued: Option<bool>,
    /// Whether output reached the screen while the search was open and the app has not been told yet: the lines the
    /// app lists for the matches may have changed even when the count and the selected match did not.
    find_dirty: bool,
    /// The text the search looks for (the reader of a window starts its own search with it).
    find_needle: String,
    /// Whether the text is read as a regular expression. The matches are then found by the backend (on the alternate
    /// screen by [`TerminalView::find_screen`]), and drawn here from
    /// [`TerminalView::find_pattern`] (libghostty's own search only knows plain text, so it is not started).
    find_regex: bool,
    /// The compiled expression while the search reads one and the text is a valid one.
    find_pattern: Option<regex::Regex>,
    /// What went wrong with the search of an expression, if anything.
    find_problem: Option<FindProblem>,
    /// The search of the whole history, when the terminal's backend can do it (`None`: the live screen's own search is
    /// the only one).
    find_remote: Option<RemoteFind>,
    /// The matches of an expression on the alternate screen, which no backend stores: the rows on show are all there is
    /// to search. `None` for every other search.
    find_screen: Option<pattern::ScreenFound>,
    /// Counts the searches of the whole history that were started, to tell a page of the current one from an old one.
    find_generation: u64,
    /// The live screen state while the history reader is on show (`vt` is then the reader, see [`crate::history`]);
    /// `None` the rest of the time. The program's output, its queries and every input that follows the program's modes
    /// (keys, paste, mouse) go to this one, never to the reader.
    parked: Option<Vt>,
    /// What the view knows of the history reading: the source, what the shown window covers, a read on its way.
    history: HistoryState,
    /// The task that reads a window (replaced or dropped when the reader is left).
    history_task: Option<Task<()>>,
    /// The task that reads the text of a selection that reaches beyond the shown window (see [`TerminalView::copy`]).
    /// It outlives the reader on purpose: a copy that was asked for is finished even when a key leaves the reader.
    copy_task: Option<Task<()>>,
    /// The window row (in pixels from the top of the window) down to which something of the app covers the top of the
    /// screen while a search is open (the find page's list); the selected match is kept below it. Zero: nothing.
    find_cover: Pixels,
    /// The task that gives the search bounded steps (see [`TerminalView::find_tick`]); dropped when the bar closes.
    find_task: Option<Task<()>>,
    /// Where the pointer rests over the view (window pixels), or `None` once it left: the link under it is looked for
    /// there while the link key is held.
    pointer: Option<Point<Pixels>>,
    /// What the link under the pointer opens, while the link key is held and there is one.
    link: Option<Target>,
    /// Where that link shows (viewport row, first column, last column per row): the underline is drawn there.
    link_spans: Spans,
    /// The terminal's folder on this computer, for the paths that are not absolute (see [`TerminalView::set_link_context`]).
    link_folder: Option<PathBuf>,
    /// Whether the program runs on another machine: its paths name files over there, so only addresses open.
    link_remote: bool,
    /// How the addresses of the app's own links begin; `None` while the text has none (see
    /// [`TerminalView::set_own_links`]).
    own_links: Option<&'static str>,
    /// Whether the pointer is on one of them.
    own_hover: bool,
    /// The small pictures beside the `read` lines of an agent that has read picture files (see [`crate::read_pictures`]);
    /// only the lines in sight have one.
    read_pictures: ReadPictures,
    /// Where those files are read from; `None` while the feature is off for this terminal (not an agent that shows such
    /// lines, or the person turned it off).
    read_source: Option<Arc<dyn PictureSource>>,
    /// The program's folder as the core reports it: the base of a relative path in a `read` line.
    read_folder: Option<String>,
    /// The lines of the last paint that name a picture: where a pointer or a click on a block lands.
    read_anchors: Vec<read_pictures::Anchor>,
    /// Where the screen's cells were in the last paint (window pixels), with the anchors above.
    read_grid: Bounds<Pixels>,
    /// A left press on the block of a line that has its picture, waiting for its release: where it was. A release
    /// close to it is a click and opens the preview; a drag is a selection of the text.
    read_press: Option<(read_pictures::Key, Point<Pixels>)>,
    /// The timer that paints again once the pointer has rested long enough on a line; a new one replaces the old.
    read_wake: Option<Task<()>>,
}
impl TerminalView {
    /// A view for a program whose screen is `vt`.
    ///
    /// # Parameters
    /// - `vt`: the screen state (set its options, such as `option_as_alt`, before).
    /// - `io`: how to reach the program.
    /// - `font`: the family and size the screen is drawn with (the family must be registered with the text system).
    /// - `padding`: space around the screen, in logical pixels.
    /// - `cx`: the view context.
    pub fn new(
        vt: Vt,
        io: Rc<dyn TerminalIo>,
        font: GridFont,
        padding: f32,
        cx: &mut Context<Self>,
    ) -> Self {
        let (cols, rows) = (vt.cols, vt.rows);
        TerminalView {
            vt,
            io,
            focus: cx.focus_handle(),
            focus_listeners: Vec::new(),
            font,
            padding: px(padding),
            background: hsla_of(theme().bg),
            measured: None,
            metrics: None,
            grid: (cols, rows),
            origin: Point::default(),
            scale: 1.0,
            cell_device: (0, 0),
            size: SizeToProgram::new((cols, rows)),
            size_task: None,
            settle: None,
            settle_task: None,
            answers: None,
            frozen: None,
            last_drawn: None,
            ink: hsla_of(theme().fg),
            accent: hsla_of(theme().cursor),
            backlog: Backlog::new(),
            draining: false,
            drain_task: None,
            hold_task: None,
            images: ImageCache::default(),
            pictures: Vec::new(),
            area: Size::default(),
            bar_drag: None,
            bar_hover: false,
            bar_held: false,
            bar_seen: None,
            bar_timer: None,
            compress_task: None,
            compress_running: false,
            compress_supported: true,
            scroll_speed: 1.0,
            copy_on_select: true,
            ctrl_v_pastes: false,
            scrolled: Point::default(),
            buttons_down: Vec::new(),
            size_elsewhere: false,
            selecting: false,
            selection_pointer: Point::default(),
            selection_scroll: None,
            composition: Composition::default(),
            cursor_at: None,
            painted: 0,
            find_open: false,
            find_queued: None,
            find_dirty: false,
            find_needle: String::new(),
            find_regex: false,
            find_pattern: None,
            find_problem: None,
            find_screen: None,
            find_remote: None,
            find_generation: 0,
            parked: None,
            history: HistoryState::new(),
            history_task: None,
            copy_task: None,
            find_task: None,
            find_cover: px(0.),
            pointer: None,
            link: None,
            link_spans: Vec::new(),
            link_folder: None,
            link_remote: false,
            own_links: None,
            own_hover: false,
            read_pictures: ReadPictures::default(),
            read_source: None,
            read_folder: None,
            read_anchors: Vec::new(),
            read_grid: Bounds::default(),
            read_press: None,
            read_wake: None,
        }
    }
    /// The screen state the program writes to: the parked live one while the history reader is on show, else the shown
    /// one.
    fn live_mut(&mut self) -> &mut Vt {
        match self.parked.as_mut() {
            Some(live) => live,
            None => &mut self.vt,
        }
    }

    /// The screen state the program writes to, for reading (see [`TerminalView::live_mut`]).
    fn live(&self) -> &Vt {
        self.parked.as_ref().unwrap_or(&self.vt)
    }

    /// Tells the view where this terminal's far history can be read from. Called at every frame; it does something
    /// only when the connection changes (a new `key`), so the source is made once per connection.
    ///
    /// # Parameters
    /// - `key`: names the connection the source reads through (any number that differs between connections); `None`
    ///   when the terminal's backend cannot page its history, which leaves the live screen's own scroll-back in use.
    /// - `make`: makes the source; it is called only when `key` is new.
    /// - `cx`: the view context.
    // TEST:history::tests (the rules); checked in a real window (docs/design.md, "How the desktop should use the history")
    pub fn set_history(
        &mut self,
        key: Option<usize>,
        make: impl FnOnce() -> Arc<dyn HistorySource>,
        cx: &mut Context<Self>,
    ) {
        if self.history.key == key {
            return;
        }
        self.leave_history();
        self.history.key = key;
        self.history.source = key.map(|_| make());
        self.history.gave_up = false;
        self.history.rest_until = None;
        cx.notify();
    }

    /// Whether the far history is on show instead of the live screen.
    pub fn history_shown(&self) -> bool {
        self.parked.is_some()
    }

    /// Whether the backend's stored history applies to what is on the screen right now: there is a usable source and
    /// no full-screen program owns the alternate screen (nothing of the alternate screen is stored by the backend).
    // TEST:view::tests[alternate_screen_disables_backend_history_features]
    fn history_available(&self) -> bool {
        history_available_on_screen(self.history.usable(), self.live().alt_screen())
    }

    /// Goes back to the live screen: the reader is dropped, a read on its way is forgotten. Nothing happens when the
    /// live screen is already on show.
    ///
    /// # Returns
    /// `true` when the reader was on show.
    // TEST:history::tests (the rules); checked in a real window
    fn leave_history(&mut self) -> bool {
        // A read that was asked for before is not used when it comes.
        self.history.generation += 1;
        self.history.fetching = false;
        self.history.want_top = None;
        self.history.pending_up = 0;
        self.history.last_centre = None;
        self.history_task = None;
        // What was selected on the reader goes with it (the live screen state has its own selection, if any).
        self.history.selection = None;
        self.history.press = None;
        self.history.own_gesture = false;
        self.history.anchors.clear();
        let Some(live) = self.parked.take() else {
            return false;
        };
        self.vt = live;
        self.history.shown = None;
        // A "select all" made on the reader is gone with it; one made on the live screen stays while that screen still
        // shows it.
        if self.history.all_on_reader {
            self.history.all_selected = false;
        }
        self.history.all_on_reader = false;
        self.history.all_selected =
            self.history.all_selected && self.vt.selection_positions().is_some();
        true
    }

    /// A wheel turn that scrolls back: through the far history when there is one, else the live screen's own
    /// scroll-back.
    ///
    /// # Parameters
    /// - `up`: toward older rows.
    /// - `lines`: how many rows.
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// `true` when the far history took the turn; `false` leaves it to the live screen.
    // TEST:history::tests (the rules); checked in a real window
    fn history_wheel(&mut self, up: bool, lines: usize, cx: &mut Context<Self>) -> bool {
        // A search of the live screen's text only (no search of the whole history) keeps that screen on show.
        if !self.history_available() || (self.find_open && self.find_remote.is_none()) {
            return false;
        }
        if self.history.shown.is_some() {
            let delta = lines as isize;
            self.vt.scroll_viewport(if up { -delta } else { delta });
            self.history_scrolled(cx);
            return true;
        }
        // Only from the newest output: a live screen that was scrolled by its own scroll-back goes on doing that.
        let sb = self.vt.scrollbar();
        if !up || sb.offset + sb.len < sb.total {
            return false;
        }
        if self.history.fetching {
            self.history.pending_up += lines as u64;
            return true;
        }
        self.begin_history(lines, cx)
    }

    /// Starts the first read, when the person scrolls back from the live screen.
    ///
    /// # Parameters
    /// - `lines`: how many rows the wheel went up.
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// `true` when a read was started; `false` when the live screen should take the turn (a recent failure, a screen that
    /// waits for a redraw).
    fn begin_history(&mut self, lines: usize, cx: &mut Context<Self>) -> bool {
        let Some(source) = self.history.source.clone() else {
            return false;
        };
        if self
            .history
            .rest_until
            .is_some_and(|until| Instant::now() < until)
            || self.frozen.is_some()
            || self.metrics.is_none()
        {
            return false;
        }
        let (cols, rows) = (self.vt.cols, self.vt.rows);
        let generation = self.history.generation;
        self.history.fetching = true;
        self.history.pending_up = 0;
        self.history_task = Some(cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    history::enter(
                        source.as_ref(),
                        cols,
                        rows,
                        lines as u64,
                        &std::thread::sleep,
                    )
                })
                .await;
            let _ = this.update(cx, |view, cx| view.history_arrived(generation, outcome, cx));
        }));
        true
    }

    /// Starts the read that shows a row of the far history at once (the match of a search the person went to), whether
    /// the live screen or another window is on show. A read on its way for another place is forgotten, and a recent
    /// failure does not stop it: the person asked for this place.
    ///
    /// # Parameters
    /// - `top`: the first row the screen should show, a number of the whole history.
    /// - `cx`: the view context.
    // TEST:history::tests[a_row_far_above_the_live_screen_is_read_at_once]
    fn begin_history_at(&mut self, top: u64, cx: &mut Context<Self>) {
        let Some(source) = self.history.source.clone() else {
            return;
        };
        // A screen that waits for a redraw after a resize is not read for yet; the person steps again.
        if self.frozen.is_some() || self.metrics.is_none() {
            return;
        }
        let (cols, rows) = (self.vt.cols, self.vt.rows);
        self.history.generation += 1;
        let generation = self.history.generation;
        self.history.fetching = true;
        self.history.want_top = None;
        self.history.pending_up = 0;
        self.history.last_centre = None;
        self.history_task = Some(cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    history::enter_at(source.as_ref(), cols, rows, top, &std::thread::sleep)
                })
                .await;
            let _ = this.update(cx, |view, cx| view.history_arrived(generation, outcome, cx));
        }));
    }

    /// Starts the read of the window around a row, because the screen came near the edge of the shown window.
    ///
    /// # Parameters
    /// - `centre`: the row the new window is centred on.
    /// - `cx`: the view context.
    fn fetch_window(&mut self, centre: u64, cx: &mut Context<Self>) {
        let Some(source) = self.history.source.clone() else {
            return;
        };
        let (cols, rows) = (self.vt.cols, self.vt.rows);
        let generation = self.history.generation;
        self.history.fetching = true;
        self.history.last_centre = Some(centre);
        self.history_task = Some(cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    history::reload(source.as_ref(), cols, rows, centre, &std::thread::sleep)
                })
                .await;
            let _ = this.update(cx, |view, cx| view.history_arrived(generation, outcome, cx));
        }));
    }

    /// A read has ended: shows its window, or notes why there is none.
    ///
    /// # Parameters
    /// - `generation`: the generation the read was asked in; an older answer is thrown away.
    /// - `outcome`: how the read ended.
    /// - `cx`: the view context.
    // TEST:history::tests[scrolling_back_reads_the_window_above_the_live_screen] (the read); the swap is checked in a real window
    fn history_arrived(&mut self, generation: u64, outcome: Outcome, cx: &mut Context<Self>) {
        if generation != self.history.generation {
            return;
        }
        self.history.fetching = false;
        let rest = |seconds: u64| Instant::now() + Duration::from_secs(seconds);
        match outcome {
            Outcome::Entered { window, top } => {
                // A resize or a typed key while the read was on its way would have changed the generation.
                let top = top.saturating_sub(self.history.pending_up);
                self.history.pending_up = 0;
                self.show_window(window, top, cx);
            }
            Outcome::Moved { window } => {
                let Some(cover) = self.history.shown else {
                    return;
                };
                let now = cover.first + self.vt.scrollbar().offset;
                let top = self.history.want_top.take().unwrap_or(now);
                self.show_window(window, top, cx);
            }
            Outcome::Nothing => self.history.rest_until = Some(rest(2)),
            Outcome::Unavailable => {
                // The live screen's own scroll-back (and its bar) is all there is for this terminal.
                self.history.gave_up = true;
                cx.notify();
            }
            Outcome::Failed(why) => {
                tracing::warn!("the far history could not be read: {why}");
                self.history.rest_until = Some(rest(history::FAILURE_REST.as_secs()));
            }
        }
    }

    /// Puts a window on show: the reader is made and takes the place of the screen state, which is parked.
    ///
    /// # Parameters
    /// - `window`: the rows to show.
    /// - `top`: the first row the screen should show.
    /// - `cx`: the view context.
    // TEST:history::tests[the_reader_holds_the_window_and_shows_the_wanted_rows]
    fn show_window(&mut self, window: HistoryWindow, top: u64, cx: &mut Context<Self>) {
        let (cols, rows) = (self.vt.cols, self.vt.rows);
        let theme = self.live().theme().clone();
        let reader = history::reader(cols, rows, &theme, &window, top);
        let before = std::mem::replace(&mut self.vt, reader);
        // A window that replaces a window drops the old reader; the first one parks the live screen.
        if self.parked.is_none() {
            self.parked = Some(before);
        }
        self.history.shown = Some(Coverage::of(&window));
        self.history.anchors = window.anchors.clone();
        // The new reader knows nothing of a selection made on the one it replaces (or of a drag that was on its way):
        // the selection is kept in the backend's terms and is drawn again on the rows this window has.
        self.history.own_gesture = false;
        self.apply_history_selection();
        // An open search of the whole history draws its matches on the reader as well (the reader is a new screen state
        // that knows nothing of the search), and the match the person went to is the selected one.
        // (An expression is drawn from its own matches at paint time, not by libghostty's plain-text search.)
        if self.find_open
            && self.find_remote.is_some()
            && !self.find_regex
            && !self.find_needle.is_empty()
        {
            let needle = self.find_needle.clone();
            self.vt.start_search(&needle);
        }
        self.apply_find_focus();
        self.history_scrolled(cx);
        self.bar_touch(cx);
        cx.notify();
    }

    /// The reader's screen moved (the wheel, the scroll bar, a selection drag): goes back to the live screen when the
    /// newest row is in sight, and reads a new window when the screen came near the edge of the shown one.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    // TEST:history::tests[a_screen_near_the_edge_of_the_window_wants_a_new_one, the_newest_row_is_where_the_live_screen_takes_over]
    fn history_scrolled(&mut self, cx: &mut Context<Self>) {
        let Some(cover) = self.history.shown else {
            return;
        };
        let rows = self.vt.rows;
        let actual = cover.first + self.vt.scrollbar().offset;
        if cover.at_bottom(actual, rows) {
            // A selection that is in sight (or being dragged) is kept: the live screen has none of it, and the person
            // may still copy it. The reader goes when the selection does (a click, a key).
            if self.selecting || self.selection_in_sight() {
                return;
            }
            self.leave_history();
            cx.notify();
            return;
        }
        let wanted = self.history.want_top.unwrap_or(actual);
        if cover.serves(wanted, rows) {
            self.history.want_top = None;
            return;
        }
        let centre = history::centre_for(wanted, rows);
        // One read at a time; and a window that was just read around this row and still does not serve it is not asked
        // for again.
        if !self.history.fetching && self.history.last_centre != Some(centre) {
            self.fetch_window(centre, cx);
        }
    }

    /// Draws the selection that was made on the history again on the reader that is on show.
    ///
    /// The selection is kept in the backend's terms (rows of its stored lines), so a window that replaces the one it was
    /// made on shows the part of it that falls on its own rows.
    // TEST:history::tests[a_selection_is_clipped_to_the_rows_of_a_window]; checked in a real window
    fn apply_history_selection(&mut self) {
        if self.history.all_selected && self.history.all_on_reader {
            self.vt.select_all();
        } else if let Some(selection) = self.history.selection {
            let range = selection.within(&self.history.anchors, self.vt.cols);
            self.vt.select_range(range);
        }
    }

    /// Whether a selection made on the history is on the screen the reader shows now.
    ///
    /// # Returns
    /// `true` for a "select all" on the reader, or a selection of which some part is in the rows of the screen.
    // TEST:history::tests[a_selection_is_clipped_to_the_rows_of_a_window]
    fn selection_in_sight(&self) -> bool {
        if self.history.all_selected && self.history.all_on_reader {
            return true;
        }
        let Some(selection) = self.history.selection else {
            return false;
        };
        let Some((start, end)) = selection.within(&self.history.anchors, self.vt.cols) else {
            return false;
        };
        let top = self.vt.scrollbar().offset;
        u64::from(end.row) >= top && u64::from(start.row) < top + u64::from(self.vt.rows)
    }

    /// The spot of a selection that the pointer is on, in the reader that is on show.
    ///
    /// # Parameters
    /// - `col`, `row`: the cell under the pointer, in the screen's own grid.
    fn history_spot(&self, col: u16, row: u16) -> Option<Spot> {
        let col = col.min(self.vt.cols.saturating_sub(1));
        let row = row.min(self.vt.rows.saturating_sub(1));
        let screen_row = self.vt.scrollbar().offset + u64::from(row);
        spot_at(&self.history.anchors, screen_row as u32, col)
    }

    /// Takes the selection the reader's screen state now has into the history's own terms, after a step of a mouse
    /// selection that this screen state took itself.
    ///
    /// # Parameters
    /// - `step`: the step that was taken.
    /// - `col`, `row`: the cell under the pointer.
    // TEST:history::tests[a_selection_is_clipped_to_the_rows_of_a_window]; checked in a real window
    fn record_history_selection(&mut self, step: Select, col: u16, row: u16) {
        if matches!(step, Select::Press) {
            self.history.own_gesture = true;
            self.history.press = self.history_spot(col, row);
        }
        let anchors = &self.history.anchors;
        self.history.selection = self.vt.selection_positions().and_then(|p| {
            Some(HistorySelection {
                start: spot_at(anchors, p.start.row, p.start.col)?,
                end: spot_at(anchors, p.end.row, p.end.col)?,
            })
        });
    }

    /// A step of a mouse selection on a reader that replaced the one the press was made on: the screen state has lost
    /// the gesture, so the selection runs from where the button went down to the pointer, cell by cell.
    ///
    /// # Parameters
    /// - `col`, `row`: the cell under the pointer.
    // TEST:history::tests[a_selection_is_clipped_to_the_rows_of_a_window]; checked in a real window
    fn drag_on_replaced_reader(&mut self, col: u16, row: u16) {
        let (Some(press), Some(end)) = (self.history.press, self.history_spot(col, row)) else {
            return;
        };
        self.history.selection = (press != end).then_some(HistorySelection { start: press, end });
        self.apply_history_selection();
        if self.history.selection.is_none() {
            self.vt.clear_selection();
        }
    }

    /// Moves the reader's screen to a row the scroll bar was dragged to.
    ///
    /// # Parameters
    /// - `top`: the first row wanted, a number of the whole history.
    /// - `cx`: the view context.
    fn history_goto(&mut self, top: u64, cx: &mut Context<Self>) {
        let Some(cover) = self.history.shown else {
            return;
        };
        let rows = self.vt.rows;
        let top = history::clamp_top(top, cover.total.max(cover.first + cover.count), rows);
        self.history.want_top = Some(top);
        self.history.last_centre = None;
        // The nearest row the shown window has, until the window around the wanted row arrives.
        let inside = cover.clamp(top, rows);
        self.vt.scroll_to_row((inside - cover.first) as usize);
        self.history_scrolled(cx);
    }

    /// What the scroll bar shows.
    ///
    /// # Returns
    /// `(total, offset, len)` in rows: the rows there are, the first row in sight, how many are in sight; `None` when
    /// there is no bar (the far history owns scrolling but has not been opened yet).
    fn bar_metrics(&self) -> Option<(u64, u64, u64)> {
        let sb = self.vt.scrollbar();
        if let Some(cover) = self.history.shown {
            let total = cover.total.max(cover.first + cover.count);
            return Some((total, cover.first + sb.offset, sb.len));
        }
        // The live screen's own scroll-back is not the history: no bar until the history is opened.
        if self.history_available() {
            return None;
        }
        Some((sb.total, sb.offset, sb.len))
    }

    /// Turns the small pictures beside an agent's `read` lines on or off for this terminal, and tells the view where
    /// the files are. Called at every frame, so it asks for a redraw only when the pictures go on or off (the next paint
    /// then shows or drops them); a folder that changes is picked up by the next paint of its own.
    ///
    /// # Parameters
    /// - `source`: where the files are read from (this computer, or the program's machine); `None` turns the pictures off,
    ///   and every one that is shown is dropped at the next paint.
    /// - `folder`: the program's folder as the core reports it (`~` for home), for a relative path.
    /// - `cx`: the view context.
    // TEST:read_pictures::tests (the rules); the paint and the click are checked in a real window
    pub fn set_read_pictures(
        &mut self,
        source: Option<Arc<dyn PictureSource>>,
        folder: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let switched = self.read_source.is_some() != source.is_some();
        self.read_source = source;
        self.read_folder = folder;
        if switched {
            cx.notify();
        }
    }

    /// Starts reading the file of a `read` line off the screen's thread; the answer is kept if the line is still in sight
    /// when it comes, and thrown away otherwise. Finishing a read also drains the next queued line up to
    /// [`read_pictures::MAX_CONCURRENT_LOADS`].
    ///
    /// # Parameters
    /// - `key`: the line's folder and path.
    /// - `cx`: the view context.
    // TEST:read_pictures::tests[a_picture_that_arrives_after_its_line_left_is_thrown_away, concurrent_loads_are_capped_newest_first_and_drain_on_arrival, a_departed_load_still_unblocks_queued_lines]
    fn load_read_picture(&mut self, key: read_pictures::Key, cx: &mut Context<Self>) {
        let Some(source) = self.read_source.clone() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let (from, wanted) = (source.clone(), key.clone());
            let result = cx
                .background_executor()
                .spawn(async move { read_pictures::load_thumb(from.as_ref(), &wanted) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.read_pictures.arrive(&key, source, result) {
                    cx.notify();
                }
                // Even if the finished line scrolled away, freeing its concurrency slot may unblock queued lines.
                if this.read_source.is_some() {
                    for next in this.read_pictures.next_loads() {
                        this.load_read_picture(next, cx);
                    }
                }
            });
        })
        .detach();
    }
    /// Starts reading the larger picture of the line the pointer rests on, off the screen's thread; the answer is kept if
    /// the pointer is still on that line when it comes, and thrown away otherwise.
    ///
    /// # Parameters
    /// - `key`: the line's folder and path.
    /// - `fetched`: what reads the file again.
    /// - `cx`: the view context.
    // TEST:read_pictures::tests[a_hover_shows_a_larger_picture_after_a_rest]
    fn load_read_big(
        &mut self,
        key: read_pictures::Key,
        fetched: Arc<read_pictures::Fetched>,
        cx: &mut Context<Self>,
    ) {
        let fit = read_pictures::hover_fit(self.scale);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { fetched.load(fit) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.read_pictures.arrive_big(&key, result) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The line whose block is under a point, as the last paint drew them.
    ///
    /// # Parameters
    /// - `position`: the pointer, in window pixels.
    ///
    /// # Returns
    /// The key of the line, whatever the state of its picture, or `None`.
    fn read_line_at(&self, position: Point<Pixels>) -> Option<read_pictures::Key> {
        let cell = self.metrics?.size;
        let anchor = read_pictures::anchor_at(&self.read_anchors, self.read_grid, cell, position)?;
        Some(read_pictures::key_of(self.read_folder.as_deref(), anchor))
    }

    /// Whether the pointer may bring up a larger picture now: not while a selection is dragged, the scroll bar is held,
    /// a button of the program's mouse tracking is down, or the old picture waits for the program's redraw.
    fn read_hover_allowed(&self) -> bool {
        self.frozen.is_none()
            && !self.selecting
            && self.bar_drag.is_none()
            && self.buttons_down.is_empty()
    }

    /// Tells the view where it runs, so that a path in its text can be opened: relative ones need the program's folder, and
    /// a program on another machine opens addresses only (see [`links::opens_here`]). Changes nothing on the screen,
    /// so it never asks for a redraw.
    ///
    /// # Parameters
    /// - `folder`: the program's folder on this computer (`None` when it is not known, or the program runs elsewhere).
    /// - `remote`: whether the program runs on another machine.
    // TEST:links::tests[a_terminal_of_another_machine_opens_addresses_only, the_folder_of_a_pane_expands_home]
    pub fn set_link_context(&mut self, folder: Option<PathBuf>, remote: bool) {
        self.link_folder = folder;
        self.link_remote = remote;
    }
    /// Says that the text of this view has links of the app itself: a plain click on one sends [`OwnLinkClicked`] and
    /// starts no selection. Only for text the app writes; a program must not be able to make such a link.
    ///
    /// # Parameters
    /// - `prefix`: how their addresses (OSC 8) begin.
    pub fn set_own_links(&mut self, prefix: &'static str) {
        self.own_links = Some(prefix);
    }

    /// The address of the app's own link at a window position.
    ///
    /// # Parameters
    /// - `position`: the pointer, in window pixels.
    fn own_link_at(&self, position: Point<Pixels>) -> Option<String> {
        let prefix = self.own_links?;
        let (col, row) = self.cell_at(position)?;
        let address = self.vt.marked_link(col, row)?;
        address.starts_with(prefix).then_some(address)
    }

    /// Whether the program draws on the alternate screen, which has no scroll-back.
    pub fn on_alt_screen(&self) -> bool {
        self.live().alt_screen()
    }

    /// The text of the live screen, also while the far history is on show.
    ///
    /// # Parameters
    /// - `all`: with the scroll-back; otherwise only the rows on show.
    pub fn live_rows(&self, all: bool) -> Vec<String> {
        self.live().rows_of_text(all)
    }

    /// Brings a row of the scroll-back to the top of the view, after leaving the far history.
    ///
    /// # Parameters
    /// - `row`: the row, counted as in [`TerminalView::live_rows`] with the scroll-back.
    /// - `cx`: the view context.
    pub fn show_row(&mut self, row: usize, cx: &mut Context<Self>) {
        self.leave_history();
        self.vt.scroll_to_row(row);
        self.bar_touch(cx);
        cx.notify();
    }

    /// Whether a click at `pos` would go to the program: it tracks the mouse, Shift is not held and the pointer is on
    /// the screen. The window asks this before it opens its own menu on a right click, so that a program with a
    /// mouse logic of its own (a file manager that edits on a right click) keeps its right button.
    ///
    /// # Parameters
    /// - `pos`: the pointer in window coordinates.
    /// - `mods`: the modifier keys held.
    ///
    /// # Returns
    /// `true` when [`TerminalView::mouse`] would send the press to the program.
    // TEST:input::tests[a_program_takes_the_mouse_only_on_its_screen_without_shift]
    pub fn takes_mouse(&self, pos: Point<Pixels>, mods: Modifiers) -> bool {
        // The screen is the painted area; the pane's line above it and the bar are not.
        let screen = Bounds::new(self.origin - point(self.padding, self.padding), self.area);
        crate::input::program_takes_mouse(
            self.vt.mouse_tracking(),
            mods.shift,
            self.metrics.is_some() && screen.contains(&pos),
        )
    }
    /// Whether the pointer rests over the view: the window asks it when the link key goes down or up, because
    /// the view then has to be drawn again (underline and hand pointer) although nothing else changed.
    pub fn hovered(&self) -> bool {
        self.pointer.is_some()
    }
    /// Looks for the link under the pointer while the link key is held, and keeps what the drawing and the click need.
    ///
    /// # Parameters
    /// - `window`: the window (the modifiers held now).
    fn refresh_link(&mut self, window: &Window) {
        let found = self
            .pointer
            .filter(|_| link_key(&window.modifiers(), cfg!(target_os = "macos")))
            .and_then(|at| self.link_at(at));
        let (link, spans) = found.unzip();
        self.link = link;
        self.link_spans = spans.unwrap_or_default();
        // The app's own links are live without a key.
        self.own_hover = self.pointer.and_then(|at| self.own_link_at(at)).is_some();
    }
    /// The link at a window position: a web address or a file that exists here, the text's own or one the program
    /// marked (OSC 8), and where it shows.
    ///
    /// # Parameters
    /// - `position`: the pointer, in window pixels.
    ///
    /// # Returns
    /// What to open and the cells to underline, or `None` when no link is there (also while an old picture waits for the
    /// program's redraw, because the cells under the pointer are then not the ones on show).
    // TEST:vt::tests[links_follow_wrapped_lines, links_join_lines_a_program_broke], links::tests[a_path_opens_only_when_it_exists_here]; the pointer wiring is checked in a real window
    fn link_at(&self, position: Point<Pixels>) -> Option<(Target, Spans)> {
        let (col, row) = self.cell_at(position)?;
        let (folder, remote) = (self.link_folder.as_deref(), self.link_remote);
        let mut found = None;
        let hit = self.vt.link_at(col, row, |text, at, scan| {
            // Paths nothing opens (the third scan) are for link handlers, which this app does not have.
            if scan == LinkScan::Unresolved {
                return None;
            }
            let range = links::find(text, at)?;
            let target = links::opens_here(&text[range.clone()], folder, remote)?;
            // A path a program broke over lines counts only when the joined text is a file that exists.
            if scan == LinkScan::Joined && !matches!(target, Target::File(_)) {
                return None;
            }
            found = Some(target);
            Some(range)
        })?;
        // A link the program marked (OSC 8) bypasses the text: its address is the whole destination.
        let target = found.or_else(|| links::opens_here(&hit.target, folder, remote))?;
        Some((target, hit.spans))
    }
    /// The cell under a window position.
    ///
    /// # Parameters
    /// - `position`: the pointer, in window pixels.
    ///
    /// # Returns
    /// Its column and row on show (they can lie beyond the last ones); `None` left of or above the screen, before the first
    /// paint, and while an old picture waits for the program's redraw.
    fn cell_at(&self, position: Point<Pixels>) -> Option<(u16, u16)> {
        if self.frozen.is_some() {
            return None;
        }
        let cell = self.metrics.as_ref()?.size;
        let (x, y) = (
            f32::from(position.x - self.origin.x),
            f32::from(position.y - self.origin.y),
        );
        (x >= 0.0 && y >= 0.0).then(|| {
            (
                (x / f32::from(cell.width)) as u16,
                (y / f32::from(cell.height)) as u16,
            )
        })
    }

    /// The keyboard focus handle, to focus the view from outside.
    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// Makes this window the one that sets the size of a program that several windows show: the program is told this
    /// view's grid at once. A window size that still waits to rest is told when it has.
    ///
    /// Called when the person uses the terminal here: a click on the screen, a scroll, and by the app for the note that
    /// says another window has set the size and for a terminal that was made in this window. Typing needs no call: the
    /// backend gives the size to the window that types. Never called for a focus change or an attach.
    // TEST: none; checked in a real window (docs/design.md, "Several windows on one terminal")
    pub fn take_size(&mut self) {
        // A program with an explicit owner of its size (Rex) must be made the owner first; for herdr-core this is nothing.
        self.io.claim_size();
        self.io.resize(self.vt.cols, self.vt.rows);
        self.size.told_now((self.vt.cols, self.vt.rows));
        // Until the core has answered; the app looks again at the next frame.
        self.size_elsewhere = false;
    }

    /// Says whether another window has set the program's size. While it has, the pointer that only passes over the
    /// screen is not reported to the program (the backend would count the report as typing and give this window the
    /// size), and a scroll takes the size first.
    ///
    /// # Parameters
    /// - `elsewhere`: whether the size the core reports is another one than this view's grid.
    pub fn set_size_elsewhere(&mut self, elsewhere: bool) {
        self.size_elsewhere = elsewhere;
    }

    /// Tells the program that this view has the keyboard focus (the app's answer to [`FocusGained`]).
    pub fn tell_focus(&self) {
        self.io.focus(true);
    }

    /// Makes the listeners for the focus: gaining it is an event for the app ([`FocusGained`]), losing it is told to the
    /// program ([`TerminalIo::focus`]). Done once, at the first frame, because it needs the window.
    ///
    /// The focus never takes the size of a program that another window uses. A window that is put behind another one
    /// counts as losing it.
    ///
    /// # Parameters
    /// - `window`: the window the view is in.
    /// - `cx`: the view context.
    // TEST: none; checked in a real window (docs/design.md, "Several windows on one terminal")
    fn wire_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus_listeners.is_empty() {
            return;
        }
        let this = cx.weak_entity();
        let gained = window.on_focus_in(&self.focus, cx, {
            let this = this.clone();
            move |_, cx| {
                let _ = this.update(cx, |_, cx| cx.emit(FocusGained));
            }
        });
        let lost = window.on_focus_out(&self.focus, cx, move |_, _, cx| {
            let _ = this.update(cx, |view, _| view.io.focus(false));
        });
        self.focus_listeners = vec![gained, lost];
    }
    /// Frames painted so far.
    pub fn painted(&self) -> u64 {
        self.painted
    }
    /// Switches the screen's colours (the app's theme, chosen at the start or changed later).
    ///
    /// The page colour behind the screen follows the theme's background, so the padding around the cells matches.
    ///
    /// # Parameters
    /// - `theme`: the terminal colours (see `Vt::set_theme`).
    /// - `cx`: the view context (asks for a redraw).
    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.background = hsla_of(theme.bg);
        self.ink = hsla_of(theme.fg);
        self.accent = hsla_of(theme.cursor);
        self.io.colours(theme.fg, theme.bg, theme.cursor);
        // The parked live screen follows too, so it has the new colours when the reader is left.
        if let Some(live) = &mut self.parked {
            live.set_theme(theme.clone());
        }
        self.vt.set_theme(theme);
        cx.notify();
    }

    /// Changes the text size. The cell size is measured again at the next paint, which also works out the new number
    /// of columns and rows and tells the program (`TerminalIo::resize`).
    ///
    /// # Parameters
    /// - `size`: the font size in logical pixels; the same size as now does nothing.
    /// - `cx`: the view context (asks for a redraw).
    pub fn set_font_size(&mut self, size: f32, cx: &mut Context<Self>) {
        if (self.font.size - size).abs() < f32::EPSILON {
            return;
        }
        self.font.size = size;
        // `None` makes `paint` measure the font again.
        self.measured = None;
        self.metrics = None;
        cx.notify();
    }

    /// Takes output of the program: feeds the screen, gives the sender its credit back and answers the program's
    /// queries. What does not fit in one turn's time budget (a program that repaints hundreds of megabytes of
    /// pictures) waits in the backlog and is fed turn by turn, so the window keeps answering meanwhile; see
    /// [`crate::backlog`]. Ordinary output is on the screen when this returns.
    ///
    /// # Parameters
    /// - `bytes`: what the program wrote (a slice is copied, a `Vec` is taken as it is).
    /// - `cx`: the view context (asks for a redraw).
    // TEST:backlog::tests; checked in a real window with a picture flood (docs/design.md, "Lag with a long transcript")
    pub fn feed(&mut self, bytes: impl Into<Vec<u8>>, cx: &mut Context<Self>) {
        self.backlog.push(bytes.into());
        // While the task runs it takes everything in order, so nothing is fed here out of turn.
        if self.draining {
            return;
        }
        self.drain(cx);
        if !self.backlog.is_empty() {
            self.drain_wake(cx);
        }
    }

    /// Whether everything that was fed is on the screen state: a long text is taken in over several turns (see
    /// [`TerminalView::feed`]), and until then the number of rows is not the final one.
    ///
    /// # Returns
    /// `true` when nothing waits in the backlog.
    // TEST:backlog::tests; used by the conversation panel, checked in a real window
    pub fn caught_up(&self) -> bool {
        self.backlog.is_empty()
    }

    /// One turn: feeds the screen from the backlog until the time budget is used, gives the credit back for what
    /// was fed and answers the program's queries.
    ///
    /// # Parameters
    /// - `cx`: the view context (asks for a redraw).
    // TEST:backlog::tests
    fn drain(&mut self, cx: &mut Context<Self>) {
        let started = Instant::now();
        let was_held = self.parked.is_none() && self.vt.is_held();
        let was_alt = self.live().alt_screen();
        // The program's output goes to the live screen state, also while the history reader is on show.
        let live = match self.parked.as_mut() {
            Some(live) => live,
            None => &mut self.vt,
        };
        let fed = self.backlog.drain(
            backlog::BUDGET,
            || started.elapsed(),
            |piece| {
                // The redraw the program was waited for is coming in: its rest starts again.
                if let Some(settle) = &mut self.settle {
                    settle.wrote(Instant::now(), piece.len());
                }
                live.write(piece);
            },
        );
        if fed == 0 {
            return;
        }
        let now_alt = self.live().alt_screen();
        // A program that takes the mouse or the whole screen has no history to read: its screen comes back.
        if self.parked.is_some() && (self.live().mouse_tracking() || now_alt) {
            self.leave_history();
        }
        // Switching between the primary and alternate screens changes whether backend history search applies.
        if self.find_open && now_alt != was_alt {
            self.find_screen_changed(now_alt, cx);
        }
        // The matches of an open search follow the output; the app is told at the next step of the search task.
        self.find_dirty |= self.find_open;
        self.compress_wake(cx);
        self.io.credit(fed);
        let replies = self.live_mut().take_replies();
        if !replies.is_empty() {
            self.io.automatic_input(&replies);
        }
        // Forward OSC 52 clipboard writes from the program (e.g. pi, tmux, neovim) to the OS clipboard.
        let plan =
            osc52_clipboard_plan(self.live_mut().take_clipboard(), cfg!(target_os = "linux"));
        #[cfg(target_os = "linux")]
        if let Some(text) = plan.primary {
            cx.write_to_primary(ClipboardItem::new_string(text));
        }
        #[cfg(not(target_os = "linux"))]
        let _ = plan.primary;
        if let Some(text) = plan.standard {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        if plan.announce {
            cx.emit(Copied);
        }
        let now = Instant::now();
        let deadline = self.vt.render_hold_deadline();
        if self.parked.is_none() && deadline.is_some() {
            self.hold_wake(cx);
        } else {
            self.hold_task = None;
        }
        if !should_defer_hold_notify(self.parked.is_some(), was_held, deadline, now) {
            cx.notify();
        }
    }

    /// Wakes the view right after the synchronized-output hold expires so an unclosed `2026h` still paints.
    ///
    /// # Parameters
    /// - `cx`: the view context (the task ends with the view).
    // TEST:view::tests[hold_notify_skips_redundant_paints_until_hold_ends_or_expires]
    fn hold_wake(&mut self, cx: &mut Context<Self>) {
        if self.hold_task.is_some() {
            return;
        }
        self.hold_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let wait = this
                    .update(cx, |view, cx| {
                        let Some(deadline) = view.vt.render_hold_deadline() else {
                            view.hold_task = None;
                            return None;
                        };
                        let now = Instant::now();
                        if now > deadline {
                            view.hold_task = None;
                            cx.notify();
                            return None;
                        }
                        Some(deadline.saturating_duration_since(now) + Duration::from_millis(1))
                    })
                    .ok()
                    .flatten();
                match wait {
                    Some(more) => cx.background_executor().timer(more).await,
                    None => break,
                }
            }
        }));
    }

    /// Starts the task that feeds the rest of a backlog, one turn after another with a short rest between them so
    /// that the window can paint and take input. It ends when the backlog is empty.
    ///
    /// # Parameters
    /// - `cx`: the view context (the task runs on it and ends with the view).
    // TEST:backlog::tests
    fn drain_wake(&mut self, cx: &mut Context<Self>) {
        if self.draining {
            return;
        }
        self.draining = true;
        self.drain_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(backlog::REST).await;
                let more = this
                    .update(cx, |view, cx| {
                        view.drain(cx);
                        !view.backlog.is_empty()
                    })
                    .unwrap_or(false);
                if !more {
                    break;
                }
            }
            let _ = this.update(cx, |view, _| view.draining = false);
        }));
    }

    /// Sends typed or pasted bytes to the program. The screen jumps back to the newest output first, as
    /// every terminal does when you type while scrolled back.
    ///
    /// # Parameters
    /// - `bytes`: what to send (nothing happens for an empty slice).
    pub fn send(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        // Typing while the far history is on show brings the live screen back first.
        self.leave_history();
        self.vt.scroll_to_bottom();
        self.io.input(bytes);
    }
    /// Whether the view shows older output than the newest: the far history is on show, or the live screen is
    /// scrolled back into its scroll-back. The alternate screen has no scroll-back, so it is never scrolled back.
    ///
    /// # Returns
    /// `true` when the "jump to the newest output" button should be on show.
    // TEST:scrollbar::tests[a_page_above_the_newest_row_is_scrolled_back]
    pub fn scrolled_back(&self) -> bool {
        // The reader (the far history) stands in for the live screen until it is left.
        if self.parked.is_some() {
            return true;
        }
        if self.vt.alt_screen() {
            return false;
        }
        let page = self.vt.scrollbar();
        scrollbar::is_scrolled_back(page.total, page.offset, page.len)
    }

    /// Brings the newest output into view: leaves the far history if it is on show and scrolls the live screen to its
    /// bottom. Nothing is sent to the program and nothing typed is lost; the next key does the same (see
    /// [`TerminalView::send`]).
    ///
    /// # Parameters
    /// - `cx`: the view context (for a redraw).
    // TEST:history::tests (the rules); checked in a real window
    pub fn jump_to_bottom(&mut self, cx: &mut Context<Self>) {
        // A selection that was made on the reader goes with it: the newest output is what the person asked for.
        self.leave_history();
        self.vt.scroll_to_bottom();
        // The thumb shows for a moment, so the person sees where the screen went.
        self.bar_touch(cx);
        cx.notify();
    }

    /// Pastes the clipboard into the program, wrapped as the program asked (bracketed paste or not): text as it is;
    /// copied files and folders as their full paths; a copied picture (a screenshot) as the path of a file it was
    /// saved to. On a program that runs on another machine the files are sent there first and their paths there
    /// are pasted (see [`paste`]).
    ///
    /// # Parameters
    /// - `cx`: the view context (for the clipboard and a redraw).
    // TEST:paste::tests (the reading, quoting and saving); the view itself is checked in a real window (docs/design.md, "Pasting files and pictures")
    pub fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        match paste::read(&item) {
            Clip::Files(paths) => self.paste_files(paths, false, cx),
            Clip::Text(text) => self.paste_text(&text, cx),
            Clip::Picture(format, bytes) => {
                match paste::picture_file(&paste::temp_base(), format, &bytes) {
                    Some(file) => self.paste_files(vec![file], true, cx),
                    None => cx.emit(PasteNote::Refused(Refusal::Failed)),
                }
            }
            Clip::Nothing => {}
        }
    }

    /// Pastes a text into the program the way a paste from the clipboard does (bracketed when the program asked for it),
    /// without going through the system clipboard. The clipboard panel's "Paste into pane" uses it.
    ///
    /// # Parameters
    /// - `text`: the text.
    /// - `cx`: the view context (for a redraw).
    // TEST: none; checked in a real window (docs/design.md, "Clipboard")
    pub fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let bytes = self.live_mut().paste_bytes(text);
        self.send(&bytes);
        cx.notify();
    }

    /// Ctrl+V on a program that runs on another machine, with a picture on the clipboard: sends the picture there as
    /// a file and pastes its path (see [`TerminalView::paste_files`]).
    ///
    /// # Parameters
    /// - `cx`: the view context (for the clipboard).
    ///
    /// # Returns
    /// `true` when it took the key; `false` when the program runs here or the clipboard holds no picture, so the key
    /// goes to the program as it always did.
    // TEST:paste::tests[a_picture_is_found_next_to_text]; checked in a real window (docs/design.md, "Pasting files and pictures")
    fn paste_remote_picture(&mut self, cx: &mut Context<Self>) -> bool {
        if self.io.uploader().is_none() {
            return false;
        }
        let Some((format, bytes)) = cx
            .read_from_clipboard()
            .and_then(|item| paste::picture(&item))
        else {
            return false;
        };
        match paste::picture_file(&paste::temp_base(), format, &bytes) {
            Some(file) => self.paste_files(vec![file], true, cx),
            None => cx.emit(PasteNote::Refused(Refusal::Failed)),
        }
        true
    }
    /// Pastes the paths of local files: as they are when the program runs here, or after sending each file to the
    /// program's machine when it runs elsewhere. A file that cannot go (a folder, too big, a failure) is left
    /// out, the others still go, and the first reason is told in a [`PasteNote`].
    ///
    /// # Parameters
    /// - `paths`: the local files and folders.
    /// - `temporary`: the files were made only for this paste (a clipboard picture): they are removed once sent.
    /// - `cx`: the view context.
    fn paste_files(&mut self, paths: Vec<PathBuf>, temporary: bool, cx: &mut Context<Self>) {
        let Some(upload) = self.io.uploader() else {
            // The program runs here. A screenshot thumbnail's file is gone in seconds and the program could not
            // open it anyway: it gets a copy.
            let paths = if temporary {
                paths
            } else {
                paste::stage_temporary_screenshot(&paste::temp_base(), &paths).unwrap_or(paths)
            };
            let text = paths
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            self.paste_paths(text, cx);
            return;
        };
        // Another machine: sending can take a while, so the screen says so once a second has passed.
        let finished = Rc::new(Cell::new(false));
        let waiting = finished.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            if !waiting.get() {
                let _ = this.update(cx, |_, cx| cx.emit(PasteNote::Sending));
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let (there, refused) = cx
                .background_executor()
                .spawn(async move {
                    let mut there = Vec::new();
                    let mut refused = None;
                    for path in &paths {
                        let sent = match paste::upload_refusal(path) {
                            Some(why) => Err(why),
                            None => upload(path).map_err(|why| {
                                tracing::warn!(target: "paste", "sending a file failed: {why}");
                                Refusal::Failed
                            }),
                        };
                        match sent {
                            Ok(path_there) => there.push(path_there),
                            Err(why) => refused = refused.or(Some(why)),
                        }
                    }
                    if temporary {
                        for path in &paths {
                            let _ = std::fs::remove_file(path);
                        }
                    }
                    (there, refused)
                })
                .await;
            // The pane may have closed meanwhile: then there is nothing to paste into.
            let _ = this.update(cx, |this, cx| {
                finished.set(true);
                cx.emit(PasteNote::Done);
                if !there.is_empty() {
                    this.paste_paths(there, cx);
                }
                if let Some(why) = refused {
                    cx.emit(PasteNote::Refused(why));
                }
            });
        })
        .detach();
    }
    /// Pastes paths into the program, quoted for the shell and with a space after the last one (never Enter).
    ///
    /// # Parameters
    /// - `paths`: the paths as the program's machine knows them.
    /// - `cx`: the view context; a path that cannot be pasted safely is reported as a [`PasteNote`].
    fn paste_paths(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        match paste::quote_paths(&paths) {
            Ok(text) => {
                let bytes = self.live_mut().paste_bytes(&text);
                self.send(&bytes);
                cx.notify();
            }
            Err(why) => cx.emit(PasteNote::Refused(why)),
        }
    }
    /// Copies the selection to the clipboard.
    ///
    /// Copies the selection to the clipboard (and the primary selection on Linux).
    ///
    /// # Parameters
    /// - `cx`: the view context (for the clipboard).
    ///
    /// # Returns
    /// `false` when nothing is selected (the clipboard is then left alone).
    // TEST:history::tests[a_selection_inside_a_window_needs_no_backend]; checked in a real window (docs/design.md, "Step 2, a selection beyond the window")
    pub fn copy(&mut self, cx: &mut Context<Self>) -> bool {
        // A selection that reaches rows the screen state does not hold (the reader has one window of the stored history)
        // is read by the backend, which has all of it.
        if let Some((source, selection)) = self.far_copy() {
            self.copy_far(source, selection, cx);
            return true;
        }
        let Some(text) = self.vt.selection_text() else {
            return false;
        };
        Self::put_on_clipboard(text, cx);
        true
    }

    /// Writes copied text to the clipboard (and the primary selection on Linux) and tells the app.
    fn put_on_clipboard(text: String, cx: &mut Context<Self>) {
        #[cfg(target_os = "linux")]
        cx.write_to_primary(ClipboardItem::new_string(text.clone()));
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        cx.emit(Copied);
    }

    /// Whether the selection on show goes beyond what the screen state holds, so that the backend has to read the text.
    ///
    /// # Returns
    /// The source and the selection (`None`: the whole stored history, for a "select all"); `None` when the screen
    /// state's own text is the selection's text.
    // TEST:history::tests[a_selection_inside_a_window_needs_no_backend]
    fn far_copy(&self) -> Option<(Arc<dyn HistorySource>, Option<HistorySelection>)> {
        if !self.history_available() {
            return None;
        }
        let source = self.history.source.clone().filter(|s| s.can_copy())?;
        if self.history.all_selected {
            // The screen state still shows the selection (a stale flag is not trusted).
            return self
                .vt
                .selection_positions()
                .is_some()
                .then_some((source, None));
        }
        self.history.shown?;
        let selection = self.history.selection?;
        (!selection.inside(&self.history.anchors)).then_some((source, Some(selection)))
    }

    /// Reads the text of a far selection from the backend and puts it on the clipboard.
    ///
    /// # Parameters
    /// - `source`: where the rows come from.
    /// - `selection`: the selection, or `None` for the whole stored history.
    /// - `cx`: the view context.
    // TEST:history::tests[a_selection_inside_a_window_needs_no_backend]; checked in a real window (docs/design.md, "Step 2, a selection beyond the window")
    fn copy_far(
        &mut self,
        source: Arc<dyn HistorySource>,
        selection: Option<HistorySelection>,
        cx: &mut Context<Self>,
    ) {
        let (cols, rows) = (self.vt.cols, self.vt.rows);
        self.copy_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { history::copy_text(source.as_ref(), cols, rows, selection) })
                .await;
            let _ = this.update(cx, |_, cx| match result {
                Ok(text) => Self::put_on_clipboard(text, cx),
                Err(Failure::TooBig) => cx.emit(CopyNote::TooBig),
                Err(why) => {
                    tracing::warn!("the far history could not be copied: {why:?}");
                    cx.emit(CopyNote::Failed);
                }
            });
        }));
    }
    /// Selects the whole screen and its history (also updating the primary selection on Linux).
    ///
    /// # Parameters
    /// - `cx`: the view context (asks for a redraw).
    // TEST:history::tests[a_selection_inside_a_window_needs_no_backend]; checked in a real window (docs/design.md, "Step 2, a selection beyond the window")
    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        self.history.forget_selection();
        self.vt.select_all();
        // The screen state selects the rows it holds; what the copy takes is all that the backend stores (a copy asks
        // for the oldest and the newest row then). An old backend that cannot copy leaves it with the rows held.
        let far = self.far_copy_possible();
        self.history.all_selected = far;
        self.history.all_on_reader = far && self.history.shown.is_some();
        #[cfg(target_os = "linux")]
        if !far && let Some(text) = self.vt.selection_text() {
            cx.write_to_primary(ClipboardItem::new_string(text));
        }
        cx.notify();
    }

    /// Whether the backend can read the text of a selection of this terminal's stored history.
    fn far_copy_possible(&self) -> bool {
        self.history_available()
            && self
                .history
                .source
                .as_ref()
                .is_some_and(|source| source.can_copy())
    }
    /// Removes the selection.
    ///
    /// # Parameters
    /// - `cx`: the view context (asks for a redraw).
    pub fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.vt.clear_selection();
        self.history.forget_selection();
        // A reader that was kept for the selection's sake goes now.
        self.history_scrolled(cx);
        cx.notify();
    }
    /// Starts or changes the search of this terminal's screen and history. The matches are drawn on the screen (the
    /// selected one stronger) and the search is given bounded steps by a task, so a long history never stops the
    /// window. An empty needle keeps the search open and shows nothing.
    ///
    /// # Parameters
    /// - `needle`: the text to look for (case does not matter).
    /// - `regex`: read the text as a regular expression, where that is possible ([`TerminalView::find_can_regex`]). The
    ///   matches then come from the backend's whole history, or from the rows on show while a full-screen program has the
    ///   alternate screen, and are drawn on the screen from the compiled expression. A text that is not an expression finds nothing and sets
    ///   [`TerminalView::find_problem`].
    /// - `cx`: the view context (starts the task, asks for a redraw).
    // TEST:vt::tests[terminal_search_matches_case_insensitively_and_wraps_navigation, terminal_search_covers_scrollback_and_its_state_is_per_terminal]; pattern::tests; the task and the app's bar are checked in a real window
    pub fn find_set(&mut self, needle: &str, regex: bool, cx: &mut Context<Self>) {
        // The live screen's own search looks into its text, so the reader makes way for it; a search of the whole history
        // (when the backend has one) is started beside it and brings the matches the screen does not hold.
        self.stop_remote_find();
        self.leave_history();
        self.find_open = true;
        self.find_queued = None;
        self.find_dirty = false;
        self.find_needle = needle.to_owned();
        self.find_regex = regex;
        self.find_pattern = None;
        self.find_problem = None;
        self.find_screen = None;
        self.vt.set_search_focus(None);
        if regex {
            // libghostty's search would look for the expression's own characters and draw those: it stays off, and the
            // matches of the backend's search are drawn from the compiled expression (see `TerminalView::paint_frame`).
            self.vt.clear_search();
            if !needle.is_empty() {
                match pattern::compile(needle) {
                    Ok(compiled) => {
                        self.find_pattern = Some(compiled);
                        self.start_pattern_find(cx);
                    }
                    Err(why) => {
                        tracing::debug!("the search text is not a regular expression: {why}");
                        self.find_problem = Some(FindProblem::BadPattern);
                    }
                }
            }
        } else {
            self.vt.start_search(needle);
            self.start_remote_find(cx);
        }
        self.ensure_find_task(cx);
        cx.emit(FindChanged);
        cx.notify();
    }

    /// Moves to the next older match (`previous` false, up the history) or the next newer one (`previous` true). A
    /// search that has not finished indexing keeps the step and takes it as soon as it has.
    ///
    /// # Parameters
    /// - `previous`: the direction (false = toward older text, as the up arrow of the find page).
    /// - `cx`: the view context.
    // TEST:vt::tests[terminal_search_matches_case_insensitively_and_wraps_navigation, terminal_search_covers_scrollback_and_its_state_is_per_terminal]; the task and the app's bar are checked in a real window
    pub fn find_step(&mut self, previous: bool, cx: &mut Context<Self>) {
        if self.find_remote.is_some() {
            self.find_move(|found| found.navigate(previous), cx);
            return;
        }
        if self.find_screen.is_some() {
            self.find_screen_move(|found| found.navigate(previous), cx);
            return;
        }
        let progress = self.vt.search_progress();
        // Nothing to step to: no search, or a finished one with no match.
        if !self.find_open || (progress.complete && progress.total == 0) {
            return;
        }
        if progress.complete {
            self.find_queued = None;
            if self.vt.search_navigate(previous) {
                self.find_reveal();
                self.bar_touch(cx);
                cx.emit(FindChanged);
                cx.notify();
            }
        } else {
            self.find_queued = Some(previous);
            self.ensure_find_task(cx);
        }
    }

    /// Ends the search: the matches are no longer drawn and the task stops.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    pub fn find_end(&mut self, cx: &mut Context<Self>) {
        self.stop_remote_find();
        self.find_open = false;
        self.find_queued = None;
        self.find_dirty = false;
        self.find_task = None;
        self.find_needle.clear();
        self.find_regex = false;
        self.find_pattern = None;
        self.find_problem = None;
        self.find_screen = None;
        // The screen on show and the live screen parked behind a reader both draw matches until they are told not to.
        self.vt.set_search_focus(None);
        self.vt.clear_search();
        if let Some(live) = self.parked.as_mut() {
            live.clear_search();
        }
        cx.emit(FindChanged);
        cx.notify();
    }

    /// How far the search is: the matches counted so far, which one is selected, and whether it has finished. A search
    /// of the whole history or of an expression on the alternate screen counts its own matches; otherwise the live
    /// screen's search does.
    pub fn find_progress(&self) -> crate::vt::SearchProgress {
        match (&self.find_remote, &self.find_screen) {
            (Some(remote), _) => remote.found.progress(),
            (None, Some(screen)) => screen.progress(),
            (None, None) => self.vt.search_progress(),
        }
    }

    /// Whether this terminal can be searched for a regular expression, so the find page may offer the switch to one:
    /// its backend can search the whole history for one, or a full-screen program has the alternate screen. That screen
    /// is searched by the window itself, whatever the backend can do, because no backend stores it.
    // TEST: none; checked in a real window (docs/design.md, "Regular expression on the alternate screen")
    pub fn find_can_regex(&self) -> bool {
        self.find_only_screen()
            || (self.history_available()
                && self
                    .history
                    .source
                    .as_ref()
                    .is_some_and(|source| source.can_search() && source.can_regex_search()))
    }

    /// Whether a search sees nothing but the rows on show, because a full-screen program has the alternate screen: what
    /// such a program scrolled away is in the program alone, so the find page says so.
    pub fn find_only_screen(&self) -> bool {
        self.live().alt_screen()
    }

    /// What went wrong with the search of a regular expression, if anything (`None` for a search of plain text).
    pub fn find_problem(&self) -> Option<FindProblem> {
        self.find_problem
    }

    /// Tells the view how far down the window something covers the screen while the search is open, so that the
    /// selected match is never left hidden under it (see [`TerminalView::find_select`]).
    ///
    /// # Parameters
    /// - `bottom`: the covered part's lower edge in window pixels from the top of the window (zero: nothing covers it).
    // TEST: none; checked in a real window (docs/design.md, "Find in the terminal")
    pub fn find_cover(&mut self, bottom: Pixels) {
        self.find_cover = bottom;
    }

    /// Scrolls the screen, if need be, so that the selected match is not under the covered part: a match in the
    /// covered rows is moved to the first row below it (the history does not move the other way, so a match at the
    /// very top of the history stays where it is).
    fn find_reveal(&mut self) {
        let Some(row) = self.vt.selected_match_row() else {
            return;
        };
        let hidden = self.find_covered_rows();
        let row = i64::from(row);
        if row < hidden {
            self.vt.scroll_viewport(-((hidden + 1 - row) as isize));
        }
    }

    /// A few matches of the search with the text of the line each is on, newest first (what the app's find page lists).
    ///
    /// # Parameters
    /// - `from`: the first wanted place in the newest-to-oldest list.
    /// - `count`: how many at most.
    ///
    /// # Returns
    /// The matches at those places.
    // TEST:vt::tests[search_lines_give_the_text_around_each_match]
    pub fn find_lines(&self, from: usize, count: usize) -> Vec<crate::vt::SearchLine> {
        match (&self.find_remote, &self.find_screen) {
            (Some(remote), _) => remote.found.lines(from, count),
            (None, Some(screen)) => screen.lines(from, count),
            (None, None) => self.vt.search_lines(from, count),
        }
    }

    /// Goes to the match at a place of the newest-to-oldest list: selects it and scrolls it into view. Does nothing
    /// until the search has finished indexing.
    ///
    /// # Parameters
    /// - `index`: the place (0 is the newest match).
    /// - `cx`: the view context.
    // TEST:vt::tests[search_select_goes_to_any_match]
    pub fn find_select(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.find_open && self.find_remote.is_some() {
            self.find_move(|found| found.select(index), cx);
            return;
        }
        if self.find_screen.is_some() {
            self.find_screen_move(|found| found.select(index), cx);
            return;
        }
        if self.find_open && self.vt.search_select(index) {
            self.find_reveal();
            self.bar_touch(cx);
            cx.emit(FindChanged);
            cx.notify();
        }
    }

    /// Whether a search is open on this terminal.
    pub fn find_is_open(&self) -> bool {
        self.find_open
    }

    /// Starts the search task when none is going.
    fn ensure_find_task(&mut self, cx: &mut Context<Self>) {
        if self.find_task.is_some() {
            return;
        }
        self.find_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let next = this
                    .update(cx, |view, cx| view.find_tick(cx))
                    .ok()
                    .flatten();
                let Some(wait) = next else { break };
                cx.background_executor().timer(wait).await;
            }
        }));
    }

    /// One bounded step of the search: indexing goes on, a queued step to another match is taken once the index is
    /// complete, and the app is told when what its bar shows changed.
    ///
    /// # Returns
    /// How long to wait before the next step, or `None` when the search is closed.
    fn find_tick(&mut self, cx: &mut Context<Self>) -> Option<Duration> {
        if !self.find_open {
            return None;
        }
        // The rows of the matches were counted at one width: another width (the window was resized) asks again.
        if self
            .find_remote
            .as_ref()
            .is_some_and(|remote| remote.cols != self.vt.cols)
        {
            self.stop_remote_find();
            self.start_remote_find(cx);
            cx.emit(FindChanged);
            cx.notify();
        }
        // With a search of the whole history, the live screen's own search only draws the matches on the screen.
        let remote = self.find_remote.is_some();
        let before = self.find_progress();
        let mut changed = self.vt.progress_search();
        if !remote
            && self.vt.search_progress().complete
            && let Some(previous) = self.find_queued.take()
        {
            let moved = self.vt.search_navigate(previous);
            if moved {
                self.find_reveal();
            }
            changed |= moved;
        }
        // Output printed since the last step: a line that holds a match can have changed without the count or the
        // selected match changing, so the app has to read the lines it lists again.
        let printed = std::mem::take(&mut self.find_dirty);
        if changed && !remote {
            self.bar_touch(cx);
        }
        // The matches of an expression on the alternate screen are read while the screen is drawn: told here.
        let screen = self.find_screen.as_mut();
        let news = screen.is_some_and(|screen| screen.take_news());
        if changed || printed || news {
            if printed || news || self.find_progress() != before {
                cx.emit(FindChanged);
            }
            cx.notify();
        }
        let screen_waits = (self.find_screen.as_ref()).is_some_and(|s| !s.progress().complete);
        let busy =
            !self.vt.search_progress().complete || self.find_queued.is_some() || screen_waits;
        Some(if busy { FIND_BUSY } else { FIND_IDLE })
    }

    /// The rows from the top of the grid down to the lower edge of what the app lays over the screen while a search is
    /// open (see [`TerminalView::find_cover`]), rounded up; 0 before the first paint has measured the cells.
    fn find_covered_rows(&self) -> i64 {
        let Some(metrics) = self.metrics else {
            return 0;
        };
        let cell = f32::from(metrics.size.height).max(1.0);
        ((f32::from(self.find_cover - self.origin.y) / cell).ceil() as i64).max(0)
    }

    /// Starts the search of the backend's whole history for the words the search holds, when the terminal's backend
    /// has one. Its pages come from a task: the first after a short wait (a burst of typing asks once), the next as soon
    /// as one has been taken.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    // TEST:history::tests[a_search_counts_the_rows_before_its_first_page, pages_make_one_list_newest_first]; checked in a real window against a scratch dogr-backend
    fn start_remote_find(&mut self, cx: &mut Context<Self>) {
        let Some(source) = self.history.source.clone().filter(|source| {
            self.history_available()
                    && source.can_search()
                    // An expression is only sent to a backend that reads it as one: any other would look for its
                    // characters and answer with matches that are not matches.
                    && (!self.find_regex || source.can_regex_search())
        }) else {
            return;
        };
        if self.find_needle.is_empty() {
            return;
        }
        let (cols, rows) = (self.vt.cols, self.vt.rows);
        self.find_generation += 1;
        let generation = self.find_generation;
        let cancel = Cancel::new();
        let (query, regex, flag) = (self.find_needle.clone(), self.find_regex, cancel.clone());
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(history::SEARCH_SETTLE).await;
            let mut before: Option<Cursor> = None;
            loop {
                let (source, query, flag) = (source.clone(), query.clone(), flag.clone());
                let outcome = cx
                    .background_executor()
                    .spawn(async move {
                        history::search_step(
                            source.as_ref(),
                            Query {
                                text: &query,
                                regex,
                            },
                            cols,
                            rows,
                            before,
                            &flag,
                            &std::thread::sleep,
                        )
                    })
                    .await;
                let next = this
                    .update(cx, |view, cx| {
                        view.find_page_arrived(generation, outcome, cx)
                    })
                    .ok()
                    .flatten();
                match next {
                    Some(cursor) => before = Some(cursor),
                    None => break,
                }
            }
        });
        self.find_remote = Some(RemoteFind {
            found: Found::new(),
            cancel,
            generation,
            cols,
            _task: task,
        });
    }

    /// Starts the search of the compiled expression where its text is: on the alternate screen while a full-screen program
    /// has it (the matches come with the next picture that is drawn), in the backend's history otherwise.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    fn start_pattern_find(&mut self, cx: &mut Context<Self>) {
        if self.find_only_screen() {
            self.find_screen = Some(pattern::ScreenFound::default());
            return;
        }
        self.start_remote_find(cx);
        // No search of the history was possible (the backend cannot read an expression).
        if self.find_remote.is_none() {
            self.find_problem = Some(FindProblem::Failed);
        }
    }

    /// Changes the selected match of an expression on the alternate screen. Nothing is scrolled: every match is on the
    /// screen, and only the program could move it from under the find page.
    ///
    /// # Parameters
    /// - `change`: moves the selection in the list; says whether it did.
    /// - `cx`: the view context.
    fn find_screen_move(
        &mut self,
        change: impl FnOnce(&mut pattern::ScreenFound) -> bool,
        cx: &mut Context<Self>,
    ) {
        if self.find_screen.as_mut().is_some_and(change) {
            cx.emit(FindChanged);
            cx.notify();
        }
    }

    /// Ends the search of the whole history: the call on its way is told to stop, the list is dropped, and the
    /// selection highlight is given back to libghostty's own search.
    fn stop_remote_find(&mut self) {
        if let Some(remote) = self.find_remote.take() {
            remote.cancel.cancel();
            self.vt.set_search_focus(None);
        }
    }

    /// Reconciles an open search when the program enters or leaves the alternate screen. Entering stops any backend
    /// history search (nothing of the alternate screen is stored): plain text goes on in libghostty's live search and an
    /// expression in the rows on show. Leaving takes both back to the backend's history; an expression whose backend
    /// cannot search for one goes on as plain text.
    ///
    /// # Parameters
    /// - `alt_screen`: whether the terminal is now on the alternate screen.
    /// - `cx`: the view context.
    fn find_screen_changed(&mut self, alt_screen: bool, cx: &mut Context<Self>) {
        if alt_screen {
            self.stop_remote_find();
        } else {
            self.find_screen = None;
        }
        if self.find_regex && !self.find_can_regex() {
            self.find_regex = false;
            self.find_pattern = None;
            self.find_problem = None;
            if !self.find_needle.is_empty() {
                self.vt.start_search(&self.find_needle);
            }
        }
        if self.find_pattern.is_some() {
            // A failed read of the history says nothing about the screen, and the other way round.
            self.find_problem = None;
            self.start_pattern_find(cx);
        } else if !alt_screen
            && !self.find_regex
            && !self.find_needle.is_empty()
            && self.find_remote.is_none()
        {
            self.start_remote_find(cx);
        }
        self.vt.progress_search();
        cx.emit(FindChanged);
    }

    /// A page of the search of the whole history has come (or the call ended).
    ///
    /// # Parameters
    /// - `generation`: the search the page was asked for; a page of an older one is thrown away.
    /// - `outcome`: how the call ended.
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// Where the task asks for the next page, or `None` when the search is over (complete, replaced or failed).
    fn find_page_arrived(
        &mut self,
        generation: u64,
        outcome: SearchOutcome,
        cx: &mut Context<Self>,
    ) -> Option<Cursor> {
        let remote = self
            .find_remote
            .as_mut()
            .filter(|remote| remote.generation == generation)?;
        let next = match outcome {
            SearchOutcome::Page(page) => remote.found.add(page),
            SearchOutcome::Cancelled => return None,
            SearchOutcome::Unavailable | SearchOutcome::Failed(_) => {
                if let SearchOutcome::Failed(why) = &outcome {
                    tracing::warn!("the search of the far history failed: {why}");
                }
                // The live screen's own search is what is left; a reader on show makes way for it. (An expression has
                // no such search to fall back on: it says the search failed.)
                self.stop_remote_find();
                self.leave_history();
                if self.find_regex {
                    self.find_problem = Some(FindProblem::Failed);
                }
                cx.emit(FindChanged);
                cx.notify();
                return None;
            }
        };
        cx.emit(FindChanged);
        cx.notify();
        next
    }

    /// Changes the selected match of the search of the whole history and shows it.
    ///
    /// # Parameters
    /// - `change`: moves the selection in the list; says whether it did.
    /// - `cx`: the view context.
    fn find_move(&mut self, change: impl FnOnce(&mut Found) -> bool, cx: &mut Context<Self>) {
        let moved = self
            .find_remote
            .as_mut()
            .is_some_and(|remote| change(&mut remote.found));
        if moved {
            self.find_reveal_hit(cx);
            self.bar_touch(cx);
            cx.emit(FindChanged);
            cx.notify();
        }
    }

    /// Shows the selected match of the search of the whole history: when its row is not on the screen (or is under what
    /// the app lays over it), the screen goes to the row, reading the window around it when the shown one does not
    /// hold it. The match's row is then marked as the selected one.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    // TEST:history::tests[a_row_far_above_the_live_screen_is_read_at_once]; checked in a real window against a scratch dogr-backend
    fn find_reveal_hit(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self
            .find_remote
            .as_ref()
            .and_then(|remote| remote.found.selected_row())
        else {
            return;
        };
        let rows = self.vt.rows;
        let hidden = self.find_covered_rows().max(0) as u64;
        if let Some(cover) = self.history.shown {
            let top = cover.first + self.vt.scrollbar().offset;
            if row >= top + hidden && row < top + u64::from(rows) {
                // In sight already: only the mark moves.
                self.apply_find_focus();
                cx.notify();
                return;
            }
        }
        // The match goes a third of the free room down the screen, so a few rows of what was written before it show too.
        let above = hidden + 1 + u64::from(rows).saturating_sub(hidden + 1) / 3;
        let top = row.saturating_sub(above);
        match self.history.shown {
            Some(cover) if cover.serves(top, rows) => {
                self.history_goto(top, cx);
                self.apply_find_focus();
            }
            _ => self.begin_history_at(top, cx),
        }
    }

    /// Marks the match of the selected row as the selected one on the screen that is on show (the reader), or marks none
    /// when the live screen is on show (its matches are all drawn alike).
    fn apply_find_focus(&mut self) {
        let focus = self
            .history
            .shown
            .zip(
                self.find_remote
                    .as_ref()
                    .and_then(|remote| remote.found.selected_row()),
            )
            .and_then(|(cover, row)| row.checked_sub(cover.first))
            .and_then(|row| u32::try_from(row).ok());
        self.vt.set_search_focus(focus);
    }

    /// The pointer position inside the grid in logical pixels (never negative).
    fn local(&self, p: Point<Pixels>) -> (f32, f32) {
        (
            f32::from(p.x - self.origin.x).max(0.0),
            f32::from(p.y - self.origin.y).max(0.0),
        )
    }
    /// A pointer position and the grid size for mouse reports, in device pixels (SGR-pixels mode reports pixels,
    /// as in Ghostty), or `None` before the first paint has measured the cells.
    fn mouse_at(&self, p: Point<Pixels>) -> Option<((f32, f32), GridSize)> {
        let m = self.metrics?;
        let ((x, y), s) = (self.local(p), self.scale);
        Some((
            (x * s, y * s),
            (
                self.vt.cols as u32,
                self.vt.rows as u32,
                f32::from(m.size.width) * s,
                f32::from(m.size.height) * s,
            ),
        ))
    }
    /// Sends a mouse event to a program that tracks the mouse.
    ///
    /// # Parameters
    /// - `action`: press, release or motion.
    /// - `button`: the button (`None` for plain motion).
    /// - `pos`: the pointer in window coordinates.
    /// - `mods`: the modifier keys held.
    ///
    /// # Returns
    /// Whether the program took the event. Shift keeps the mouse for the view (selecting), and an event of a
    /// button that went down elsewhere is not ours.
    // TEST:input::tests[only_buttons_pressed_here_are_followed]
    fn mouse(
        &mut self,
        action: GhosttyMouseAction,
        button: Option<MouseButton>,
        pos: Point<Pixels>,
        mods: Modifiers,
    ) -> bool {
        if !track_mouse_button(&mut self.buttons_down, action, button) {
            return false;
        }
        if !self.vt.mouse_tracking() || mods.shift {
            return false;
        }
        // A pointer that only passes over a terminal another window is using is not use of it here: the report would count
        // as typing and take the size.
        if button.is_none() && self.buttons_down.is_empty() && self.size_elsewhere {
            return true;
        }
        let Some(((x, y), size)) = self.mouse_at(pos) else {
            return false;
        };
        let b = button.map(|b| match b {
            MouseButton::Left => GHOSTTY_MOUSE_BUTTON_LEFT,
            MouseButton::Right => GHOSTTY_MOUSE_BUTTON_RIGHT,
            MouseButton::Middle => GHOSTTY_MOUSE_BUTTON_MIDDLE,
            _ => GHOSTTY_MOUSE_BUTTON_UNKNOWN,
        });
        let any = !self.buttons_down.is_empty();
        let bytes = self
            .vt
            .encode_mouse(action, b, mouse_mods(mods), x, y, size, any);
        if !bytes.is_empty() {
            self.io.input(&bytes);
        }
        true
    }
    /// A key press: a command (copy, paste, select all), or the bytes the program should get.
    fn key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        if let Some(command) = shortcut(k, cfg!(target_os = "macos"), self.ctrl_v_pastes) {
            match command {
                Shortcut::Copy => {
                    self.copy(cx);
                }
                Shortcut::Paste => self.paste(cx),
                Shortcut::SelectAll => self.select_all(cx),
                Shortcut::Find => cx.emit(FindRequested),
            }
            cx.stop_propagation();
            return;
        }
        // Other Cmd chords (quit, window, menu) belong to the app, never to the program.
        if k.modifiers.platform {
            return;
        }
        // If Ctrl+V is not a paste shortcut, an app may use the key to read its own machine's clipboard. Preserve
        // the remote picture exception: send a local clipboard picture as a file and paste its path instead.
        if k.key == "v"
            && k.modifiers.control
            && !k.modifiers.shift
            && !k.modifiers.alt
            && self.paste_remote_picture(cx)
        {
            cx.stop_propagation();
            return;
        }
        // Typing clears a selection; pressing a modifier alone does not.
        if !k.key.starts_with("shift") && !k.key.starts_with("control") && !k.key.starts_with("alt")
        {
            self.clear_selection(cx);
        }
        // The keys follow the modes of the program's screen, not of the reader.
        if let Some(bytes) = key_bytes(self.live_mut(), k) {
            self.send(&bytes);
            cx.stop_propagation();
        }
    }
    /// A wheel or touchpad scroll: to a program that tracks the mouse as wheel buttons; on the alternate screen
    /// (a pager, an editor) as arrow keys; otherwise it scrolls the history.
    // TEST:input::tests[wheel_steps_become_mouse_button_presses, touchpad_moves_add_up_to_whole_lines]
    fn scroll(&mut self, ev: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let Some(m) = self.metrics else {
            return;
        };
        let steps = scroll_delta_steps(
            &mut self.scrolled,
            ev.delta,
            ev.touch_phase,
            m.size,
            self.vt.cols,
            self.vt.rows,
            self.scroll_speed,
            cfg!(target_os = "macos"),
        );
        let n = steps.y.unsigned_abs() as usize;
        if steps.x == 0 && n == 0 {
            return;
        }
        // Scrolling is use of the terminal in this window, as a click is: the screen is laid out for this window first.
        if self.size_elsewhere {
            self.take_size();
        }
        let up = steps.y > 0;
        if self.vt.mouse_tracking() {
            if let Some(((x, y), size)) = self.mouse_at(ev.position) {
                let out = scroll_mouse_bytes(&mut self.vt, steps, ev.modifiers, x, y, size);
                if !out.is_empty() {
                    self.io.input(&out);
                }
            }
        } else if n == 0 {
            return;
        } else if self.vt.alt_screen() {
            let key = if up {
                GHOSTTY_KEY_ARROW_UP
            } else {
                GHOSTTY_KEY_ARROW_DOWN
            };
            let mut out = Vec::new();
            for _ in 0..n {
                out.extend(self.vt.encode_key(key, 0, 0, None, None));
            }
            self.io.input(&out);
        } else if self.history_wheel(up, n, cx) {
            self.bar_touch(cx);
        } else {
            self.vt
                .scroll_viewport(if up { -(n as isize) } else { n as isize });
            self.bar_touch(cx);
        }
        cx.notify();
    }
    /// A left button press: focus, then the program's (if it tracks the mouse), a click on a picture (the app is told
    /// with [`PictureClicked`]) or a selection.
    fn left_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        // The press that grabbed the scroll bar's thumb (its handler ran first, the view is its parent) is not a
        // click on the screen: no program report, no selection.
        if self.bar_drag.is_some() {
            return;
        }
        // A program shared with other windows takes the size of the one used last: say what this one has.
        self.take_size();
        // While the old picture waits for the program's redraw, the screen under the pointer is not the one the
        // cells of the screen state describe: no report to the program, no selection, no picture click.
        if self.frozen.is_some() {
            return;
        }
        // A link of the app itself: the app acts on it.
        if let Some(address) = self.own_link_at(ev.position) {
            cx.emit(OwnLinkClicked(address));
            return;
        }
        // The link key held over a link: the click opens it with the system's own program. It is neither a report to
        // the program nor the start of a selection (as in herdr-app).
        if link_key(&ev.modifiers, cfg!(target_os = "macos"))
            && let Some((target, _)) = self.link_at(ev.position)
        {
            links::open(&target);
            return;
        }
        // The block of a `read` line that has its picture is the window's own, not the program's: a press on it is not
        // reported even when the program tracks the mouse. It is a click (the preview opens when the button comes up
        // near where it went down, see `drag_up`) or the start of a selection of the text.
        self.read_press = None;
        let read_line = self
            .read_line_at(ev.position)
            .filter(|key| self.read_pictures.ready(key));
        if read_line.is_none()
            && self.mouse(
                GHOSTTY_MOUSE_ACTION_PRESS,
                Some(ev.button),
                ev.position,
                ev.modifiers,
            )
        {
            // The program took the click: an old selection ends, so a copy cannot repeat it.
            self.clear_selection(cx);
        } else if let Some(clicked) = self.clicked_picture(ev.position) {
            // A picture over the text is not text: no selection starts on it, an old one ends.
            self.clear_selection(cx);
            cx.emit(clicked);
        } else {
            self.read_press = read_line.map(|key| (key, ev.position));
            self.start_selection(ev.position, cx);
        }
    }
    /// The picture under a pointer position with what a preview needs of it.
    ///
    /// # Parameters
    /// - `position`: the pointer, in window pixels.
    ///
    /// # Returns
    /// The click, or `None` when no picture is there (or libghostty no longer holds the pixels of one it holds).
    // TEST:images::tests[a_click_hits_the_topmost_picture_over_the_text]
    fn clicked_picture(&self, position: Point<Pixels>) -> Option<PictureClicked> {
        let drawn = picture_at(&self.pictures, self.origin, position)?;
        // A small picture beside an agent's `read` line is the window's, not the program's: it is clicked through its
        // line (see `read_click`), which also takes the rest of the block.
        if drawn.fetched.is_some() {
            return None;
        }
        let whole = match &drawn.stored {
            Some(original) => Whole::Stored(original.clone()),
            None => {
                // libghostty holds this one whole: read it now (a picture it holds is small).
                let (width, height, bgra) = self
                    .vt
                    .image_bgra(drawn.image_id, [0, 0, u32::MAX, u32::MAX])?;
                Whole::Held(Arc::new(Decoded {
                    width,
                    height,
                    bgra,
                }))
            }
        };
        Some(PictureClicked {
            image: drawn.image.clone(),
            whole,
            scale: self.scale,
        })
    }
    /// The preview that a click on the block of a `read` line opens.
    ///
    /// # Parameters
    /// - `key`: the line.
    ///
    /// # Returns
    /// The click (the whole file is read again when the preview asks for it), or `None` when the line has no picture.
    // TEST:read_pictures::tests[a_click_on_the_block_opens_the_preview_of_a_ready_line]
    fn read_click(&self, key: &read_pictures::Key) -> Option<PictureClicked> {
        let (image, fetched) = self.read_pictures.click_of(key)?;
        Some(PictureClicked {
            image,
            whole: Whole::Fetched(fetched),
            scale: self.scale,
        })
    }
    /// A right or middle button press: forwards mouse-tracked clicks to the program, and pastes Linux primary selection on
    /// an unclaimed middle click.
    fn other_down(&mut self, ev: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let handled = self.mouse(
            GHOSTTY_MOUSE_ACTION_PRESS,
            Some(ev.button),
            ev.position,
            ev.modifiers,
        );
        #[cfg(target_os = "linux")]
        if !handled
            && ev.button == MouseButton::Middle
            && let Some(text) = cx
                .read_from_primary()
                .and_then(|item| item.text())
                .filter(|text| !text.is_empty())
        {
            let bytes = self.live_mut().paste_bytes(&text);
            self.send(&bytes);
            cx.notify();
        }
        #[cfg(not(target_os = "linux"))]
        let _ = handled;
    }
    /// The pointer moved over the view with no button down: a program that tracks all motion gets it.
    fn hover(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.pointer = Some(ev.position);
        // Links are live only while the link key is held: the screen is drawn again for the underline and the hand
        // pointer, and once more when the pointer leaves a link.
        if link_key(&ev.modifiers, cfg!(target_os = "macos")) || self.link.is_some() {
            cx.notify();
        }
        // The app's own links need no key: only the hand pointer changes.
        if self.own_link_at(ev.position).is_some() != self.own_hover {
            cx.notify();
        }
        // The pointer came onto the block of a `read` line, or left it, or went to another: the larger picture and the
        // underline follow, so the screen is drawn again.
        let on_line = if self.read_hover_allowed() {
            self.read_line_at(ev.position)
        } else {
            None
        };
        if on_line.as_ref() != self.read_pictures.hover_key() {
            cx.notify();
        }
        if !self.selecting && ev.pressed_button.is_none() {
            self.mouse(GHOSTTY_MOUSE_ACTION_MOTION, None, ev.position, ev.modifiers);
        }
    }
    /// The pointer moved anywhere in the window (also outside the view, so a drag that leaves it goes on).
    /// A button drag goes to the program, or extends the selection.
    fn drag_move(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        if let Some(grab) = self.bar_drag {
            if ev.pressed_button == Some(MouseButton::Left) {
                self.scroll_bar_to(ev.position, grab, cx);
            } else {
                // The button came up where nobody saw it (outside the window): the drag ends.
                self.bar_drag = None;
                cx.notify();
            }
            return;
        }
        if !self.selecting && ev.pressed_button.is_some() && !self.buttons_down.is_empty() {
            self.mouse(
                GHOSTTY_MOUSE_ACTION_MOTION,
                ev.pressed_button,
                ev.position,
                ev.modifiers,
            );
        }
        if self.selecting {
            self.selection_pointer = ev.position;
            if ev.pressed_button == Some(MouseButton::Left) {
                self.select(Select::Drag, ev.position, cx);
            } else {
                // The button came up where nobody saw it (outside the window): end the drag here.
                self.finish_selection(Some(ev.position), cx);
            }
        }
    }
    /// A button came up anywhere in the window: the end of a drag, or the release the program waits for.
    fn drag_up(&mut self, ev: &MouseUpEvent, cx: &mut Context<Self>) {
        if self.bar_drag.is_some() && ev.button == MouseButton::Left {
            self.bar_drag = None;
            cx.notify();
            return;
        }
        if (!self.selecting || ev.button != MouseButton::Left)
            && self.buttons_down.contains(&ev.button)
        {
            self.mouse(
                GHOSTTY_MOUSE_ACTION_RELEASE,
                Some(ev.button),
                ev.position,
                ev.modifiers,
            );
        }
        if self.selecting && ev.button == MouseButton::Left {
            let press = self.read_press.take();
            self.finish_selection(Some(ev.position), cx);
            cx.stop_propagation();
            // A press on the block of a `read` line that ends where it began is a click: the preview opens. A drag is
            // a selection of the text and has been finished as one.
            if let Some((key, at)) = press
                && (f32::from(ev.position.x - at.x).abs() <= CLICK_SLOP
                    && f32::from(ev.position.y - at.y).abs() <= CLICK_SLOP)
                && let Some(clicked) = self.read_click(&key)
            {
                self.clear_selection(cx);
                cx.emit(clicked);
            }
        }
    }
    /// The scroll bar's track as the top edge in the window and the height, in logical pixels: the view's whole height.
    fn bar_track(&self) -> (f32, f32) {
        (
            f32::from(self.origin.y - self.padding),
            f32::from(self.area.height),
        )
    }

    /// The scroll bar's thumb now, if the program has history to scroll.
    ///
    /// # Returns
    /// The thumb, or `None` when everything shows (no history, or the alternate screen).
    // TEST:scrollbar::tests[no_history_no_thumb]
    fn bar_thumb(&self) -> Option<scrollbar::Thumb> {
        let (total, offset, len) = self.bar_metrics()?;
        scrollbar::thumb(total, offset, len, self.bar_track().1)
    }

    /// Starts the wait that ends with the program being told the grid (a newer change replaces it, which cancels
    /// the older timer).
    ///
    /// # Parameters
    /// - `cx`: the view context (the task runs on it and ends with the view).
    // TEST:view::tests[the_program_is_told_the_size_once_it_rests]
    fn size_wake(&mut self, cx: &mut Context<Self>) {
        self.size_task = Some(cx.spawn(async move |this, cx| {
            let mut wait = RESIZE_REST;
            loop {
                cx.background_executor().timer(wait).await;
                let rest = this
                    .update(cx, |view, cx| {
                        match view.size.due(
                            Instant::now(),
                            dogr_platform::pointer::primary_button_down(),
                        ) {
                            Rest::Tell(grid) => {
                                view.apply_size(grid, cx);
                                Rest::Nothing
                            }
                            other => other,
                        }
                    })
                    .unwrap_or(Rest::Nothing);
                match rest {
                    // Woke a little early: look again when the rest is over.
                    Rest::Wait(more) => wait = more,
                    _ => break,
                }
            }
        }));
    }

    /// Gives the screen state a new grid, and answers what the program asked of it meanwhile.
    ///
    /// # Parameters
    /// - `cols`, `rows`: the grid in cells; the cell is the one last measured (`cell_device`).
    fn resize_screen(&mut self, cols: u16, rows: u16) {
        // The reader's rows were wrapped for the old width: the live screen comes back (the person scrolls again).
        self.leave_history();
        self.vt
            .resize(cols, rows, self.cell_device.0, self.cell_device.1);
        // A program that asked for size reports (mode 2048) is answered by the resize itself.
        let replies = self.vt.take_replies();
        if !replies.is_empty() {
            self.io.automatic_input(&replies);
        }
    }

    /// The window's size has rested: the program is told the grid and the screen takes it. The screen as it was
    /// stays on show, under the waiting mark once the wait is long enough, until the program's redraw is in (see
    /// [`crate::settle`]), then the new arrangement replaces it at once.
    ///
    /// # Parameters
    /// - `grid`: columns and rows the window has room for.
    /// - `cx`: the view context (the wait runs on it).
    // TEST:settle::tests; checked in a real window (docs/design.md, "Pane resize")
    fn apply_size(&mut self, grid: (u16, u16), cx: &mut Context<Self>) {
        // A second size told before the first redraw is in keeps the first picture: what is on show never changes
        // to a half-drawn screen.
        if self.frozen.is_none() {
            self.frozen = self.last_drawn.clone();
        }
        self.io.resize(grid.0, grid.1);
        self.resize_screen(grid.0, grid.1);
        if self.frozen.is_some() {
            self.settle = Some(Settle::new(Instant::now(), settle::patience(self.answers)));
            self.settle_wake(cx);
        }
        cx.notify();
    }

    /// Starts the task that ends the wait for the program's redraw and lights the blocks of the waiting mark (a newer
    /// wait replaces it, which cancels the older task).
    ///
    /// # Parameters
    /// - `cx`: the view context (the task runs on it and ends with the view).
    // TEST:settle::tests
    fn settle_wake(&mut self, cx: &mut Context<Self>) {
        self.settle_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let wait = this
                    .update(cx, |view, cx| {
                        let settle = view.settle.as_mut()?;
                        let now = Instant::now();
                        match settle.step(now) {
                            Step::Reveal => {
                                view.answers = Some(settle.answered());
                                view.settle = None;
                                view.frozen = None;
                                cx.notify();
                                None
                            }
                            Step::Wait(more) => {
                                // The mark appeared or the next block lit: the screen needs a frame.
                                if settle.mark_changed(now) {
                                    cx.notify();
                                }
                                Some(more)
                            }
                        }
                    })
                    .ok()
                    .flatten();
                match wait {
                    Some(more) => cx.background_executor().timer(more).await,
                    None => break,
                }
            }
        }));
    }

    /// Makes sure the idle compression of the scrollback is going: called whenever output arrives or the history
    /// moves. The task ticks (see [`compress_tick`]) until a pass is finished, then rests until the next call.
    ///
    /// # Parameters
    /// - `cx`: the view context (the task runs on it and ends with the view).
    // TEST:view::tests[the_idle_compression_waits_for_a_quiet_screen_and_then_finishes]
    fn compress_wake(&mut self, cx: &mut Context<Self>) {
        if self.compress_running || !self.compress_supported {
            return;
        }
        self.compress_running = true;
        self.compress_task = Some(cx.spawn(async move |this, cx| {
            let mut seen = None;
            let mut wait = COMPRESS_IDLE;
            loop {
                cx.background_executor().timer(wait).await;
                let next = this
                    .update(cx, |view, _| {
                        let next = compress_tick(&mut view.vt, &mut seen);
                        if next.is_none() {
                            view.compress_running = false;
                            // A platform that cannot compress answers "unsupported" at the first step, and then the
                            // task never starts again.
                            if view.vt.memory().is_some_and(|m| !m.compression_supported) {
                                view.compress_supported = false;
                            }
                        }
                        next
                    })
                    .ok()
                    .flatten();
                match next {
                    Some(delay) => wait = delay,
                    None => break,
                }
            }
        }));
    }

    /// Notes that the history just moved: the thumb shows (again) and starts to fade after [`scrollbar::IDLE`].
    ///
    /// # Parameters
    /// - `cx`: the view context (the timer that wakes the view when the fade begins).
    // TEST:scrollbar::tests[the_thumb_stays_then_fades_then_is_gone]
    fn bar_touch(&mut self, cx: &mut Context<Self>) {
        self.compress_wake(cx);
        self.bar_seen = Some(Instant::now());
        // A newer scroll replaces the timer, so only the last one wakes the view.
        self.bar_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(scrollbar::IDLE).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        }));
    }

    /// How much of the thumb shows now: all of it while it is dragged or while the pointer rests on it in sight,
    /// otherwise as [`scrollbar::shown`] says for the time since the history last moved.
    fn bar_alpha(&self) -> f32 {
        if self.bar_drag.is_some() || (self.bar_hover && self.bar_held) {
            return 1.0;
        }
        self.bar_seen
            .map_or(0.0, |seen| scrollbar::shown(seen.elapsed()))
    }

    /// A press on the scroll bar: takes the thumb (a press beside it brings the thumb under the pointer) and starts
    /// the drag that [`TerminalView::drag_move`] follows.
    fn bar_down(&mut self, ev: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if ev.button != MouseButton::Left {
            return;
        }
        let Some(thumb) = self.bar_thumb() else {
            return;
        };
        let held = scrollbar::grab(thumb, f32::from(ev.position.y) - self.bar_track().0);
        self.bar_drag = Some(held);
        self.scroll_bar_to(ev.position, held, cx);
    }

    /// Scrolls the history to where the thumb, held `grab` pixels below its top, is when the pointer is at `pos`.
    ///
    /// # Parameters
    /// - `pos`: the pointer in window coordinates (it may be outside the bar and the view).
    /// - `grab`: how far below the thumb's top the pointer holds it.
    /// - `cx`: the view context.
    // TEST:scrollbar::tests[a_dragged_thumb_gives_back_the_row_it_shows, a_thumb_dragged_out_of_the_track_stops_at_the_ends]
    fn scroll_bar_to(&mut self, pos: Point<Pixels>, grab: f32, cx: &mut Context<Self>) {
        let Some((total, offset, len)) = self.bar_metrics() else {
            return;
        };
        let (top, track) = self.bar_track();
        let Some(thumb) = scrollbar::thumb(total, offset, len, track) else {
            return;
        };
        let wanted = f32::from(pos.y) - top - grab;
        let row = scrollbar::row_at(total, len, track, thumb.height, wanted);
        if row != offset {
            if self.history.shown.is_some() {
                self.history_goto(row, cx);
            } else {
                self.vt.scroll_to_row(row as usize);
            }
        }
        self.bar_touch(cx);
        cx.notify();
    }

    /// Starts a selection drag at `pos` and a timer that scrolls the history while the pointer is above or below
    /// the screen.
    fn start_selection(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        self.selecting = true;
        self.selection_pointer = pos;
        self.select(Select::Press, pos, cx);
        self.selection_scroll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                let keep = this
                    .update(cx, |this, cx| {
                        if !this.selecting {
                            return false;
                        }
                        let Some(m) = this.metrics else {
                            return true;
                        };
                        let y = f32::from(this.selection_pointer.y - this.origin.y);
                        let lines =
                            selection_scroll_lines(y, f32::from(m.size.height), this.vt.rows);
                        if lines != 0 {
                            this.vt.scroll_viewport(lines);
                            this.history_scrolled(cx);
                            this.bar_touch(cx);
                            // The text under the pointer changed: extend the selection to it.
                            this.select(Select::Drag, this.selection_pointer, cx);
                        }
                        true
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        }));
    }
    /// Ends a selection drag. With a position the selection is finished there; without one it is dropped.
    fn finish_selection(&mut self, pos: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        self.selecting = false;
        self.selection_scroll = None;
        self.buttons_down.retain(|b| *b != MouseButton::Left);
        if let Some(pos) = pos {
            self.select(Select::Release, pos, cx);
            // A selection that goes beyond the window is copied by the backend (the primary selection then waits for
            // a copy: its text is not here yet).
            #[cfg(target_os = "linux")]
            if self.far_copy().is_none()
                && let Some(text) = self.vt.selection_text()
            {
                cx.write_to_primary(ClipboardItem::new_string(text));
            }
        } else {
            self.vt.clear_selection();
            self.history.forget_selection();
            self.history_scrolled(cx);
            cx.notify();
        }
    }
    /// One step of a selection gesture at `pos` (press, drag or release); a release copies if asked to.
    fn select(&mut self, step: Select, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(m) = self.metrics else {
            return;
        };
        let (x, y) = self.local(pos);
        let (cw, ch) = (f32::from(m.size.width), f32::from(m.size.height));
        let (col, row) = ((x / cw) as u16, (y / ch) as u16);
        let height = ch * self.vt.rows as f32;
        let in_reader = self.history.shown.is_some();
        if matches!(step, Select::Press) {
            // A new selection is not a "select all" any more.
            self.history.all_selected = false;
            self.history.all_on_reader = false;
        }
        if in_reader && !self.history.own_gesture && !matches!(step, Select::Press) {
            // The reader replaced the one the press was made on: this screen state has no gesture to go on with.
            self.drag_on_replaced_reader(col, row);
        } else {
            self.vt.select(step, col, row, x, y, cw, height);
            if in_reader {
                self.record_history_selection(step, col, row);
            }
        }
        if matches!(step, Select::Release) && self.copy_on_select {
            self.copy(cx);
        }
        // A click that selects nothing, at the bottom of the history, lets go of the reader.
        if in_reader && matches!(step, Select::Release) {
            self.history_scrolled(cx);
        }
        cx.notify();
    }
    /// Draws the screen; when the area fits another number of cells, tells the program.
    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let measured = *self.measured.get_or_insert_with(|| {
            measure(window, self.font.family, fonts::REGULAR, self.font.size)
                .expect("the bundled font parses")
        });
        self.scale = window.scale_factor();
        self.origin = bounds.origin + point(self.padding, self.padding);
        // DOGR: no padding at the bottom, so the last row ends at the view's bottom edge.
        let inner = bounds.size - size(self.padding * 2., self.padding);
        // The grid and the cell the program is told come from the font's own cell, so they do not change with every
        // pixel the view grows by.
        let cols = ((inner.width / measured.size.width).floor() as u16).max(2);
        let rows = ((inner.height / measured.size.height).floor() as u16).max(1);
        let cell = device_cell(measured.size, self.scale);
        // What is left under the last whole row is shared out over the rows, so the content reaches the bottom edge
        // (a program that paints its own background to the last row shows no empty strip under it). DOGR: while the
        // content is longer than one page (there is scroll-back, or the far history is open) a small blank strip stays
        // under the last row, so scrolled content does not run into the pane's edge. The strip comes out of the rows'
        // height (a fraction of a pixel each), never out of their number, so the program is not told a new size when
        // the strip comes or goes.
        let page = self.vt.scrollbar();
        let gap = if leaves_bottom_gap(page.total, page.len, self.vt.alt_screen()) {
            bottom_gap(f32::from(inner.height), f32::from(measured.size.height))
        } else {
            0.0
        };
        let metrics = CellMetrics {
            size: size(
                measured.size.width,
                px(fit_row_height_leaving(
                    f32::from(inner.height),
                    rows,
                    f32::from(measured.size.height),
                    gap,
                )),
            ),
            ..measured
        };
        self.metrics = Some(metrics);
        if cell != self.cell_device {
            // The first size, and a new cell (a font change): the screen and the program take the grid at once, and
            // nothing waits for a redraw. The cell first: a program woken by the new size asks for it right away.
            self.cell_device = cell;
            self.io.cell_size(cell.0, cell.1);
            self.grid = (cols, rows);
            self.size_task = None;
            self.settle = None;
            self.settle_task = None;
            self.frozen = None;
            if let Some((c, r)) = self.size.change((cols, rows), Instant::now(), true) {
                self.io.resize(c, r);
            }
            self.resize_screen(cols, rows);
        } else if (cols, rows) != self.grid {
            // DOGR: a new size of the window changes nothing on the screen yet: it keeps the arrangement it has (blank
            // space at the right of a wider window, a cut-off edge in a narrower one). Once the size has rested the
            // program is told and the screen takes the grid (see `apply_size`, `RESIZE_REST` and `crate::settle`).
            self.grid = (cols, rows);
            self.size.change((cols, rows), Instant::now(), false);
            self.size_wake(cx);
        }
        // Pictures kept on disk that nobody can scroll back to any more are dropped before anything is decoded for them.
        self.vt.sweep_pictures();
        // The pictures of the live screen are made (and decoded) even while the old picture is on show, so they are
        // ready when it goes.
        let live_pictures = self.images.prepare(&self.vt, metrics.size, self.scale);
        // The window keeps a painted picture in its atlas until told otherwise: drop the ones nobody shows any more,
        // this terminal's and those of panes that were closed.
        for old in self
            .images
            .take_gone()
            .into_iter()
            .chain(crate::images::take_orphans())
        {
            cx.drop_image(old, Some(window));
        }
        if self.images.busy() {
            // A picture kept on disk is being decoded: look again next frame (the decoding does not wake the view).
            window.request_animation_frame();
        }
        // What is on show: the picture kept from before the program was told the new size while it redraws for it,
        // otherwise the live screen (which is then kept for the next time a size is told).
        let shown = match self.frozen.clone() {
            Some(old) => old,
            None => {
                let mut frame = self.vt.frame();
                // The matches of a regular expression are found in the cells that are on show (libghostty's search
                // does not know expressions); the match of the chosen row is drawn as the selected one.
                // On the alternate screen these cells are also what the list is made of.
                if let Some(compiled) = self.find_pattern.as_ref().filter(|_| self.find_open) {
                    frame.search_spans = match self.find_screen.as_mut() {
                        Some(screen) => screen.read(&frame.rows, compiled),
                        None => pattern::spans(
                            &frame.rows,
                            compiled,
                            self.vt.scrollbar().offset,
                            self.vt.search_focus(),
                        ),
                    };
                }
                let live = Painted {
                    frame: Rc::new(frame),
                    pictures: live_pictures,
                };
                self.last_drawn = Some(live.clone());
                live
            }
        };
        self.painted += 1;
        let frame = shown.frame.clone();
        // The small pictures after an agent's `read` lines: only the lines that are on this screen have one, so what
        // scrolled away is dropped here, and the files of new lines are read off this thread.
        let anchors = if self.read_source.is_some() {
            read_pictures::find_anchors(&frame)
        } else {
            Vec::new()
        };
        // The line the pointer rests on: its larger picture is asked for once the pointer has rested there.
        self.read_grid = Bounds::new(self.origin, inner);
        let hot = match self.pointer {
            Some(at) if self.read_hover_allowed() => {
                read_pictures::anchor_at(&anchors, self.read_grid, metrics.size, at)
                    .map(|a| read_pictures::key_of(self.read_folder.as_deref(), a))
            }
            _ => None,
        };
        self.read_pictures.point_at(hot, Instant::now());
        let read = self.read_pictures.prepare(
            &anchors,
            self.read_source.as_ref(),
            self.read_folder.as_deref(),
            metrics.size,
            self.scale,
        );
        for old in self.read_pictures.take_gone() {
            cx.drop_image(old, Some(window));
        }
        for key in read.to_load {
            self.load_read_picture(key, cx);
        }
        match self.read_pictures.big_step(Instant::now()) {
            read_pictures::BigStep::Idle => {}
            // Paint again when the rest is long enough (a new timer replaces the old one).
            read_pictures::BigStep::Wait(rest) => {
                self.read_wake = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(rest).await;
                    let _ = this.update(cx, |_, cx| cx.notify());
                }));
            }
            read_pictures::BigStep::Load(key, fetched) => self.load_read_big(key, fetched, cx),
        }
        // They are painted over the text and tested by a click after the program's own pictures.
        let mut pictures = shown.pictures;
        pictures.extend(read.drawn);
        // The screen is cut off at its own area (inside the padding): an arrangement that is wider or taller than
        // the window must not reach into the margin or the neighbouring panes.
        paint_frame(
            &frame,
            &pictures,
            Bounds::new(self.origin, inner),
            &metrics,
            &self.font,
            self.origin,
            self.accent,
            window,
            cx,
        );
        // The link under the pointer (the link key is held): a line under it, over the text.
        if self.frozen.is_none() && !self.link_spans.is_empty() {
            paint_link_underlines(
                &frame,
                &self.link_spans,
                Bounds::new(self.origin, inner),
                &metrics,
                self.origin,
                window,
            );
        }
        // The line the pointer rests on is underlined (a click on its block opens the preview), and its larger picture
        // shows under the block over everything else, on a card of the screen's own colours.
        let folder = self.read_folder.as_deref();
        if let Some(line) = self.read_pictures.hot(&anchors, folder) {
            paint_link_underlines(
                &frame,
                &[(
                    line.row as u16,
                    line.from as u16,
                    line.to.saturating_sub(1) as u16,
                )],
                Bounds::new(self.origin, inner),
                &metrics,
                self.origin,
                window,
            );
        }
        let cells = size(inner.width, metrics.size.height * frame.rows.len() as f32);
        if let Some((at, image)) =
            self.read_pictures
                .hover_view(&anchors, folder, metrics.size, self.scale, cells)
        {
            let place = Bounds::new(self.origin + at.origin, at.size);
            window.with_content_mask(
                Some(ContentMask {
                    bounds: Bounds::new(self.origin, inner),
                }),
                |window| {
                    window.paint_quad(
                        fill(place.dilate(px(HOVER_CARD_MARGIN)), self.background)
                            .corner_radii(px(HOVER_CARD_RADIUS))
                            .border_widths(px(1.0))
                            .border_color(hsla_of(theme().fg).opacity(HOVER_CARD_EDGE)),
                    );
                    // A picture that fails to upload is simply not shown; the next frame tries again.
                    let _ = window.paint_image(place, place, Corners::default(), image, 0, false);
                },
            );
        }
        // The waiting mark over the kept picture, once the redraw has taken longer than a blink.
        if self.frozen.is_some()
            && let Some(lit) = self.settle.as_ref().and_then(|s| s.mark(Instant::now()))
        {
            paint_wait(
                bounds,
                self.background,
                self.ink,
                self.accent,
                lit,
                metrics.size,
                window,
            );
        }
        // What a click is tested against, and how much room the app has for a preview.
        self.pictures = pictures;
        self.read_anchors = anchors;
        // The scroll bar's thumb is drawn from this height: a new height needs one more render to show it.
        if self.area.height != bounds.size.height {
            cx.notify();
        }
        self.area = bounds.size;
        // Where the cursor is, even when the program hides it: the input method's candidate list goes there.
        self.cursor_at = frame.cursor_cell.map(|(x, y)| {
            Bounds::new(
                self.origin
                    + point(
                        metrics.size.width * x as f32,
                        metrics.size.height * y as f32,
                    ),
                metrics.size,
            )
        });
        if let (Some(at), Some(text)) = (self.cursor_at, self.composition.text()) {
            paint_marked(
                text,
                at.origin,
                theme().fg,
                frame.bg,
                &metrics,
                &self.font,
                window,
                cx,
            );
        }
        // A drag may leave the view, so the window-wide move and release are watched in the capture phase.
        let me = cx.entity();
        window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture {
                me.update(cx, |this, cx| this.drag_move(ev, cx));
            }
        });
        let me = cx.entity();
        window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture {
                me.update(cx, |this, cx| this.drag_up(ev, cx));
            }
        });
        // While focused, the system's input methods (Pinyin, Japanese, dead keys) type into this view.
        window.handle_input(
            &self.focus,
            ElementInputHandler::new(bounds, cx.entity()),
            cx,
        );
    }
}
impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        range: std::ops::Range<usize>,
        adjusted: &mut Option<std::ops::Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let (text, range) = self.composition.slice(range);
        *adjusted = Some(range);
        Some(text)
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let len = self.composition.len_utf16();
        Some(UTF16Selection {
            range: len..len,
            reversed: false,
        })
    }
    fn marked_text_range(
        &self,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<std::ops::Range<usize>> {
        self.composition.text().map(|t| 0..t.encode_utf16().count())
    }
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.composition.clear();
        cx.notify();
    }
    /// The input method commits text: it goes to the program like typed text.
    fn replace_text_in_range(
        &mut self,
        _: Option<std::ops::Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composition.clear();
        // Committed text is typing like any other key: it clears a selection (keys the input method
        // takes never reach `key_down`, so this is the only place that sees them).
        self.clear_selection(cx);
        self.send(text.as_bytes());
        cx.notify();
    }
    /// The input method shows a preview: it is drawn at the cursor and not sent yet.
    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<std::ops::Range<usize>>,
        text: &str,
        _: Option<std::ops::Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composition.set(text);
        cx.notify();
    }
    fn bounds_for_range(
        &mut self,
        range: std::ops::Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let at = self.cursor_at?;
        let width = self.metrics.map_or(at.size.width, |m| m.size.width);
        Some(Bounds::new(
            at.origin + point(width * range.start as f32, px(0.0)),
            at.size,
        ))
    }
    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}
impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        self.wire_focus(window, cx);
        self.refresh_link(window);
        // The thumb shows only for a few seconds after the history moved (or while it is held), then fades away.
        let shown = self.bar_alpha();
        if shown > 0.0 && shown < 1.0 {
            // The fade needs a frame after every frame until it is over.
            window.request_animation_frame();
        }
        let bar = self.bar_thumb().map(|thumb| {
            // The strip at the right edge stays (a press on it still takes the thumb); the thumb sits in the blank
            // margin of the screen and is stronger while the pointer rests on the bar or holds the thumb.
            let strong = self.bar_hover || self.bar_drag.is_some();
            let width = if strong { BAR_THUMB_STRONG } else { BAR_THUMB };
            div()
                .id("terminal-scroll-bar")
                .absolute()
                .top_0()
                .bottom_0()
                .right_0()
                .w(px(BAR_WIDTH))
                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                    // Resting on a thumb that is in sight keeps it there; resting on the empty strip shows nothing.
                    this.bar_hover = *hovered;
                    if *hovered {
                        this.bar_held = this.bar_alpha() > 0.0;
                    } else if this.bar_held {
                        // The pointer left: the thumb has its few seconds again.
                        this.bar_held = false;
                        this.bar_touch(cx);
                    }
                    cx.notify();
                }))
                .on_mouse_down(MouseButton::Left, cx.listener(Self::bar_down))
                .children((shown > 0.0).then(|| {
                    div()
                        .absolute()
                        .top(px(thumb.top))
                        .right(px(BAR_INSET))
                        .w(px(width))
                        .h(px(thumb.height))
                        .rounded_full()
                        .bg(hsla_of(theme().fg)
                            .opacity(shown * if strong { BAR_STRONG_ALPHA } else { BAR_ALPHA }))
                }))
        });
        // The round button at the bottom centre that brings the newest output into view, while older output is shown.
        let jump = self.scrolled_back().then(|| {
            let line = |alpha: f32| hsla_of(theme().fg).opacity(alpha);
            div()
                .absolute()
                .bottom(px(JUMP_BOTTOM))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                // The row only places the button: the press goes to the button itself, the rest of the row's width
                // stays the screen's.
                .child(
                    div()
                        .id("terminal-jump-button")
                        .size(px(JUMP_SIZE))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .border_1()
                        .border_color(line(JUMP_LINE_ALPHA * 0.6))
                        .bg(self.background.opacity(JUMP_FILL_ALPHA))
                        .text_color(line(JUMP_LINE_ALPHA))
                        .cursor_pointer()
                        .hover(|style| {
                            style
                                .border_color(line(JUMP_LINE_STRONG_ALPHA * 0.6))
                                .text_color(line(JUMP_LINE_STRONG_ALPHA))
                        })
                        // The press is handled here and goes no further, so the screen below does not start a
                        // selection or send the click to the program.
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                this.jump_to_bottom(cx);
                            }),
                        )
                        .child(
                            gpui_kit::component::Icon::new(
                                gpui_kit::component::IconName::ArrowDown,
                            )
                            .size_4(),
                        ),
                )
        });
        // The hand pointer over a link that the link key made live, and over the block of a `read` line that has a picture.
        let over_link = self.link.is_some()
            || self.own_hover
            || self
                .read_pictures
                .hover_key()
                .is_some_and(|key| self.read_pictures.ready(key));
        // The id is needed for the hover event; the entity makes it unique among the panes of a window.
        let screen = div()
            .id(("terminal-view", cx.entity_id()))
            .size_full()
            .relative()
            .bg(self.background)
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .on_scroll(cx.listener(Self::scroll))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::left_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::other_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::other_down))
            // Files or folders dropped from a file manager are pasted as their paths, like a Cmd+V of them.
            .on_drop(cx.listener(|this, dropped: &ExternalPaths, _, cx| {
                this.paste_files(dropped.paths().to_vec(), false, cx)
            }))
            .on_mouse_move(cx.listener(Self::hover))
            // The pointer left: no link is looked for until it comes back (the underline goes at once).
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !*hovered {
                    this.pointer = None;
                    // The larger picture of a `read` line goes with the pointer.
                    if this.link.is_some() || this.read_pictures.hover_key().is_some() {
                        cx.notify();
                    }
                }
            }))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        view.update(cx, |this, cx| this.paint(bounds, window, cx))
                    },
                )
                .size_full(),
            )
            .children(bar)
            .children(jump);
        // The hand pointer over a link that the link key has made live.
        if over_link {
            screen.cursor_pointer()
        } else {
            screen
        }
    }
}

/// Whether `drain` can skip `cx.notify()` because the visible screen stayed inside an active synchronized-output
/// hold that has not yet passed its deadline.
///
/// # Parameters
/// - `parked`: whether scrollback history is currently parked in place of the live terminal.
/// - `was_held`: whether synchronized output was already active before this drain turn.
/// - `deadline`: current hold deadline after this drain turn, if still held.
/// - `now`: current monotonic time.
// TEST:view::tests[hold_notify_skips_redundant_paints_until_hold_ends_or_expires]
fn should_defer_hold_notify(
    parked: bool,
    was_held: bool,
    deadline: Option<Instant>,
    now: Instant,
) -> bool {
    !parked && was_held && deadline.is_some_and(|limit| now < limit)
}

/// Planned writes for an OSC 52 clipboard batch from [`Vt::take_clipboard`].
#[derive(Debug, Clone, PartialEq, Eq)]
struct ClipboardWritePlan {
    /// Text to write to the system clipboard (`None` leaves it unchanged; `Some("")` clears it).
    standard: Option<String>,
    /// Text to write to the Linux primary selection (`None` off Linux or when untouched).
    primary: Option<String>,
    /// Whether to emit [`Copied`]: true only when a non-empty clipboard write occurred.
    announce: bool,
}

/// Turns the raw `[standard, primary]` slots from [`Vt::take_clipboard`] into clipboard writes.
///
/// # Parameters
/// - `slots`: `[standard, primary]` drained from `Vt::take_clipboard`.
/// - `linux`: whether the Linux primary selection applies (a parameter so both branches are tested on any OS).
///
/// # Returns
/// The writes to perform and whether to show the "Copied" note.
// TEST:view::tests[osc52_clipboard_plan_announces_only_non_empty_writes]
fn osc52_clipboard_plan(slots: [Option<String>; 2], linux: bool) -> ClipboardWritePlan {
    let [standard, raw_primary] = slots;
    let primary = raw_primary.filter(|_| linux);
    let announce = standard.as_deref().is_some_and(|s| !s.is_empty())
        || primary.as_deref().is_some_and(|s| !s.is_empty());
    ClipboardWritePlan {
        standard,
        primary,
        announce,
    }
}

/// Whether the backend's stored history applies to the active screen: nothing of the alternate screen is stored on
/// disk, so scrolling, history search, regex search, and far copy stay on the live screen while a full-screen program
/// is up.
///
/// # Parameters
/// - `source_usable`: whether the terminal has a backend history source that has not given up.
/// - `alt_screen`: whether the terminal's live screen is on the alternate buffer.
///
/// # Returns
/// `true` when backend history calls apply to the visible screen.
// TEST:view::tests[alternate_screen_disables_backend_history_features]
fn history_available_on_screen(source_usable: bool, alt_screen: bool) -> bool {
    source_usable && !alt_screen
}

#[cfg(test)]
mod tests {
    // Explicit imports: `use super::*` would also bring the toolkit's own `test` attribute, which shadows `#[test]`.
    use super::{
        COMPRESS_IDLE, COMPRESS_STEP, ClipboardWritePlan, HELD_LOOK, KEY_CONTEXT, RESIZE_REST,
        Rest, SizeToProgram, compress_tick, device_cell, history_available_on_screen,
        osc52_clipboard_plan, should_defer_hold_notify, terminal_bindings,
    };
    use crate::vt::Vt;
    use gpui_kit::{KeyBinding, KeyContext, Keymap, Keystroke, actions, px, size};
    use std::time::{Duration, Instant};

    actions!(view_tests, [WindowTab]);

    /// DOGR: the toolkit's window root takes Tab, Shift+Tab and Ctrl+C before the terminal's key handler; with the
    /// terminal's own bindings in place, the terminal's context cancels them, and every other context still gets them.
    // TEST:view::{bind_keys, terminal_bindings}
    #[test]
    fn the_terminal_keeps_tab_and_shift_tab_for_the_program() {
        let window = KeyContext::parse("Root").unwrap();
        let terminal = KeyContext::parse(KEY_CONTEXT).unwrap();
        let mut bindings = vec![
            KeyBinding::new("tab", WindowTab, Some("Root")),
            KeyBinding::new("shift-tab", WindowTab, Some("Root")),
            KeyBinding::new("ctrl-c", WindowTab, Some("Root")),
        ];
        // Without the terminal's bindings the window wins everywhere (the bug).
        let before = Keymap::new(bindings.clone());
        let in_terminal = [window.clone(), terminal.clone()];
        for key in ["tab", "shift-tab", "ctrl-c"] {
            let stroke = [Keystroke::parse(key).unwrap()];
            assert_eq!(
                before.bindings_for_input(&stroke, &in_terminal).0.len(),
                1,
                "{key}"
            );
        }
        bindings.extend(terminal_bindings());
        let after = Keymap::new(bindings);
        for key in ["tab", "shift-tab", "ctrl-c"] {
            let stroke = [Keystroke::parse(key).unwrap()];
            // In the terminal: nothing is bound, so the key reaches the view's key handler.
            let (hit, _) = after.bindings_for_input(&stroke, &in_terminal);
            assert!(hit.is_empty(), "{key} must reach the program");
            // Anywhere else in the window (a form, a text field) the window's binding still works.
            let (hit, _) = after.bindings_for_input(&stroke, std::slice::from_ref(&window));
            assert_eq!(hit.len(), 1, "{key} must still move the focus in a form");
        }
    }

    /// DOGR: the idle compression waits while the screen changes, packs in bounded steps once it is quiet, stops when
    /// the pass is finished and starts again after new output.
    // TEST:view::{compress_tick}
    #[test]
    fn the_idle_compression_waits_for_a_quiet_screen_and_then_finishes() {
        let mut vt = Vt::new(80, 24);
        for line in 0..3000 {
            vt.write(
                format!("{line:05} the quick brown fox jumps over the lazy dog\r\n").as_bytes(),
            );
        }
        let mut seen = None;
        // The first tick only notes the token; a quiet second tick starts the work.
        assert_eq!(compress_tick(&mut vt, &mut seen), Some(COMPRESS_IDLE));
        assert_eq!(compress_tick(&mut vt, &mut seen), Some(COMPRESS_STEP));
        let mut ticks = 0;
        while compress_tick(&mut vt, &mut seen).is_some() {
            ticks += 1;
            assert!(ticks < 10_000, "the pass never finished");
        }
        assert!(vt.memory().is_some_and(|m| m.compressed_pages > 0));
        // New output changes the token: the delay starts again before anything is packed.
        vt.write(b"fresh output\r\n");
        assert_eq!(compress_tick(&mut vt, &mut seen), Some(COMPRESS_IDLE));
    }

    #[test]
    fn the_program_is_told_the_size_once_it_rests() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let mut size = SizeToProgram::new((80, 24));
        // A drag: a new grid every 16 ms. None is told at once, and the wait starts again at every change.
        for (i, cols) in (70u16..80).rev().enumerate() {
            assert_eq!(size.change((cols, 24), t0 + ms(16 * i as u64), false), None);
        }
        let last = t0 + ms(16 * 9);
        assert_eq!(size.due(last + ms(100), false), Rest::Wait(ms(50)));
        // Once the border rests, the program is told the last grid only, and once.
        assert_eq!(size.due(last + RESIZE_REST, false), Rest::Tell((70, 24)));
        assert_eq!(size.due(last + RESIZE_REST * 2, false), Rest::Nothing);
    }

    /// DOGR: a drag of the window border pauses; while the button is held nothing is told, and the rest is
    /// counted from the release (the last look that saw the button down).
    #[test]
    fn a_size_is_not_told_while_the_button_is_held() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let mut size = SizeToProgram::new((80, 24));
        assert_eq!(size.change((70, 24), t0, false), None);
        // A long pause with the button down: asked many times, never told.
        for step in 1..=20u64 {
            assert_eq!(size.due(t0 + ms(100 * step), true), Rest::Wait(HELD_LOOK));
        }
        let released = t0 + ms(2000);
        // Just after the release the rest starts over, then the size is told once.
        assert_eq!(size.due(released + ms(50), false), Rest::Wait(ms(100)));
        assert_eq!(
            size.due(released + RESIZE_REST, false),
            Rest::Tell((70, 24))
        );
    }

    #[test]
    fn a_size_that_goes_back_is_not_told() {
        let t0 = Instant::now();
        let mut size = SizeToProgram::new((80, 24));
        assert_eq!(size.change((70, 24), t0, false), None);
        assert_eq!(
            size.change((80, 24), t0 + Duration::from_millis(10), false),
            None
        );
        assert_eq!(size.due(t0 + RESIZE_REST * 2, false), Rest::Nothing);
        // A grid told some other way is what the program has: the old wish is gone.
        assert_eq!(size.change((60, 20), t0, false), None);
        size.told_now((60, 20));
        assert_eq!(size.due(t0 + RESIZE_REST * 2, false), Rest::Nothing);
    }

    /// DOGR: the screen keeps its arrangement until a size is told, so a click that tells the program the screen's
    /// own grid (it makes the window the leader of a shared program) must leave a different window size waiting.
    #[test]
    fn a_click_does_not_drop_a_window_size_that_still_waits() {
        let t0 = Instant::now();
        let mut size = SizeToProgram::new((80, 24));
        assert_eq!(size.change((70, 24), t0, false), None);
        size.told_now((80, 24));
        assert_eq!(size.due(t0 + RESIZE_REST, false), Rest::Tell((70, 24)));
    }

    #[test]
    fn the_first_size_and_a_new_cell_are_told_at_once() {
        let t0 = Instant::now();
        let mut size = SizeToProgram::new((80, 24));
        assert_eq!(size.change((70, 24), t0, false), None);
        // A new cell (a font change) is told at once, and it ends the wait for the earlier size.
        assert_eq!(size.change((90, 30), t0, true), Some((90, 30)));
        assert_eq!(size.due(t0 + RESIZE_REST * 2, false), Rest::Nothing);
    }

    #[test]
    fn the_cell_is_told_in_device_pixels() {
        // A 9.75 x 20.5 point cell on a 2x screen is 19.5 x 41 device pixels: rounded, never zero.
        assert_eq!(device_cell(size(px(9.75), px(20.5)), 2.0), (20, 41));
        assert_eq!(device_cell(size(px(9.75), px(20.5)), 1.0), (10, 21));
        assert_eq!(device_cell(size(px(0.1), px(0.1)), 1.0), (1, 1));
    }

    #[test]
    fn hold_notify_skips_redundant_paints_until_hold_ends_or_expires() {
        let now = Instant::now();
        let future = Some(now + Duration::from_millis(500));
        // Entering a hold or finishing one paints normally; mid-hold turns skip redundant repaints until deadline.
        assert!(!should_defer_hold_notify(false, false, future, now));
        assert!(should_defer_hold_notify(false, true, future, now));
        assert!(!should_defer_hold_notify(false, true, None, now));
        assert!(!should_defer_hold_notify(
            false,
            true,
            Some(now - Duration::from_millis(1)),
            now
        ));
        // While scrollback history is parked, output updates cannot suppress repaints via the live hold check.
        assert!(!should_defer_hold_notify(true, true, future, now));
    }

    #[test]
    fn osc52_clipboard_plan_announces_only_non_empty_writes() {
        assert_eq!(
            osc52_clipboard_plan([None, None], false),
            ClipboardWritePlan {
                standard: None,
                primary: None,
                announce: false,
            }
        );
        // Empty OSC 52 clears the clipboard without showing "Copied".
        assert_eq!(
            osc52_clipboard_plan([Some(String::new()), None], false),
            ClipboardWritePlan {
                standard: Some(String::new()),
                primary: None,
                announce: false,
            }
        );
        assert_eq!(
            osc52_clipboard_plan([Some("hello".into()), None], false),
            ClipboardWritePlan {
                standard: Some("hello".into()),
                primary: None,
                announce: true,
            }
        );
        // Primary selection is ignored off Linux and announced on Linux when non-empty.
        assert_eq!(
            osc52_clipboard_plan([None, Some("sel".into())], false),
            ClipboardWritePlan {
                standard: None,
                primary: None,
                announce: false,
            }
        );
        assert_eq!(
            osc52_clipboard_plan([None, Some("sel".into())], true),
            ClipboardWritePlan {
                standard: None,
                primary: Some("sel".into()),
                announce: true,
            }
        );
    }

    #[test]
    fn alternate_screen_disables_backend_history_features() {
        assert!(history_available_on_screen(true, false));
        assert!(!history_available_on_screen(true, true));
        assert!(!history_available_on_screen(false, false));
        assert!(!history_available_on_screen(false, true));
    }
}
