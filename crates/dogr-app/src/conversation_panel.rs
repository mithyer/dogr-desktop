//! The conversation panel of one pane: the person's questions and the agent's final answers, shown like a terminal at the
//! right side of the pane.
//!
//! The panel only reads. It follows the agent's session file (`conversation.rs`), lays the text out for its own width
//! (`turn_text.rs`) and feeds it to a [`TerminalView`] that is connected to no program, so selecting, copying, links,
//! scrolling and the theme work as in every terminal.
//!
//! Which file belongs to the pane is asked from the pane's backend again and again (`session_ask.rs`), so the panel goes
//! along when the person starts or resumes another session. A backend that cannot tell leaves the panel to the folder:
//! when it has one session that is opened, and when it has several the person chooses, because two agents may run in one
//! folder and a guess would show the wrong conversation. Every opening shows the session of the moment; only the place it
//! was scrolled to is kept, for as long as it is the same session.
//!
//! Only the newest turns are laid out at first (about [`PAGE_ROWS`] rows). A line on top asks for the older ones, a
//! page at a time, so a long session neither fills the terminal at once nor loses its beginning.
//!
//! Every question and answer has a head line that can be clicked: the window then moves the agent's own screen there
//! (`turn_jump.rs`). Where the panel sits and what the window does with it is in
//! `ui/conversation_area.rs`. See `docs/design.md`, "Conversation panel".
// TEST:conversation_panel::tests (the plain parts); the panel is checked in a real window (docs/design.md, "Conversation panel")
use crate::backend::Handle;
use crate::conversation::{self, Block, Kind, Listed, Reader};
use crate::i18n::{t, tf};
use crate::palette::Palette;
use crate::session_ask::{Follower, Step, Told};
use crate::session_files::Files;
use crate::status_dot::{DotLook, status_dot_fading};
use crate::turn_text::{self, Ground};
use crate::workspaces::age_text;
use dogr_term::fonts;
use dogr_term::paint::GridFont;
use dogr_term::view::{Copied, OwnLinkClicked, TerminalIo, TerminalView};
use dogr_term::vt::{Theme as TerminalTheme, Vt};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{IconName, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// How often the session file is looked at for new lines. A look at an unchanged file only asks for its size.
const POLL: Duration = Duration::from_secs(1);

/// How often the list of sessions is made again while it is on show (a new session, the ages).
const LIST_POLL: Duration = Duration::from_secs(3);

/// The same two for a session on another machine, where every look starts a program over there.
const REMOTE_POLL: Duration = Duration::from_secs(2);
const REMOTE_LIST_POLL: Duration = Duration::from_secs(10);

/// How often the pane's backend is asked which session the pane shows. One small call on the open connection.
const ASK_POLL: Duration = Duration::from_secs(2);

/// How long to wait before asking again whether the terminal has taken in everything it was fed.
const CATCH_UP: Duration = Duration::from_millis(10);

/// Space around the text, in logical pixels.
const PADDING: f32 = 8.0;

/// The grid the terminal starts with, in cells. No panel is this small, so the first paint always reports the real size
/// and the text is laid out only then.
const START: (u16, u16) = (2, 1);

/// Hides the cursor: nothing can be typed here. It is also what the terminal is fed when a new size needs no new layout,
/// because the terminal shows its old picture until its "program" writes something.
const HIDE_CURSOR: &[u8] = b"\x1b[?25l";

/// Empties the screen and its scroll-back before the text is written anew.
const CLEAR: &[u8] = b"\x1b[0m\x1b[H\x1b[2J\x1b[3J";

/// How the addresses of the head lines begin; the block's place in the conversation follows.
const TURN_LINK: &str = "dogr-turn:";

/// What follows [`TURN_LINK`] in the address of the line that asks for older turns.
const EARLIER: &str = "earlier";

/// About how many rows of the conversation are laid out at first, and how many more each click on the top line adds.
const PAGE_ROWS: usize = 2000;

/// How many rows of scroll-back the panel's terminal keeps. A terminal of a program keeps 10,000, which would cut off the
/// beginning of a long session once all of it was asked for. Memory is only used for rows that are there.
const KEPT_ROWS: usize = 200_000;

/// The most memory those rows may take.
const KEPT_BYTES: usize = 256 << 20;

/// How much of the text colour is mixed into the page colour behind a question: enough to stand out on light and dark
/// themes, and too little to make the text hard to read.
const GROUND_MIX: f32 = 0.14;

/// What the panel asks of the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PanelEvent {
    /// The person closed the panel.
    Close,
    /// The person went back to the list of sessions: the panel's terminal is gone, and the keyboard with it if it had it.
    Listed,
    /// A selection was copied to the clipboard.
    Copied,
    /// The head line of a block was clicked: the conversation as it is on show, and the block's place in it.
    Jump(Arc<Vec<Block>>, usize),
}

/// Where a panel was scrolled to when it was closed.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    /// The session file that was on show.
    path: PathBuf,
    /// The number of columns the text was laid out for.
    cols: usize,
    /// The first block that was laid out: the older turns that were asked for come back with the panel.
    first: usize,
    /// The first visible row.
    row: usize,
    /// The same as a part of the whole way (see [`place_of`]), for a panel of another width.
    part: f64,
}

impl Place {
    /// Where to scroll to in a text laid out for `cols` columns. With the same columns the row is right even when the
    /// conversation has grown.
    ///
    /// # Parameters
    /// - `cols`: the number of columns now.
    // TEST:conversation_panel::tests[a_closed_panel_comes_back_to_its_row]
    fn target(&self, cols: usize) -> Target {
        if cols == self.cols {
            Target::Row(self.row)
        } else {
            Target::Part(self.part)
        }
    }
}

/// Where the terminal is scrolled to after its text was written anew.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Target {
    /// This row becomes the first visible one.
    Row(usize),
    /// This part of the way from the oldest row to the newest page.
    Part(f64),
    /// The row that stands this many rows before the end becomes the first visible one: older turns were written above.
    FromEnd(usize),
}

/// What wakes the task that follows a session before its next look at the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wake {
    /// The terminal has this number of columns now.
    Cols(usize),
    /// The person asked for older turns.
    Earlier,
}

/// What the panel shows.
enum Stage {
    /// The sessions of the folder are being read.
    Looking,
    /// The sessions to choose from; empty when the folder has none yet.
    Choose(Vec<Listed>),
    /// The pane's machine could not be asked for them (it is asked again).
    Unreachable,
    /// One session.
    Follow(Follow),
}

/// Asks the pane's backend which session the pane shows. It blocks, so it is called in the background.
pub type Ask = Arc<dyn Fn() -> Told + Send + Sync>;

/// The session on show.
struct Follow {
    /// The session file.
    path: PathBuf,
    /// The conversation as it is on the screen: a click on a head line names a block of it.
    drawn: Arc<Vec<Block>>,
    /// The first block of it that is laid out; the older ones wait for a click on the top line.
    first: usize,
    /// The terminal its text is drawn in.
    screen: Screen,
    /// The session's name or first question; empty until it is known.
    title: String,
    /// What the last look at the file gave.
    state: FileState,
    /// Whether only the newest turns are on the screen, because the rest of a long session is still on its way.
    partial: bool,
    /// Where the last panel was left, until that place is on the screen: closing before then keeps it.
    kept: Option<Place>,
}

/// The terminal of the panel. It is kept when the panel goes along to another session, so the keyboard stays where it is.
struct Screen {
    /// The terminal.
    view: Entity<TerminalView>,
    /// Its new sizes, and the person's asking for older turns.
    wakes: async_channel::Receiver<Wake>,
    /// Sends to `wakes`.
    tell: async_channel::Sender<Wake>,
    /// Passes the "copied" news of the terminal on.
    _copied: Subscription,
    /// Hears the clicks on head lines.
    _clicked: Subscription,
}

/// What the last look at a session file gave.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FileState {
    /// It has not been read yet.
    Loading,
    /// It was read and nothing has been said in it.
    Empty,
    /// It was read and has something to show.
    Filled,
    /// It could not be read (it is tried again at every look).
    Unreadable,
}

/// The panel's side of a terminal that no program is behind: typing goes nowhere, and only the width is of interest.
struct NoProgram {
    /// Takes the number of columns after every new size.
    wake: async_channel::Sender<Wake>,
}

impl TerminalIo for NoProgram {
    fn input(&self, _bytes: &[u8]) {}
    fn automatic_input(&self, _bytes: &[u8]) {}
    fn credit(&self, _n: usize) {}
    fn resize(&self, cols: u16, _rows: u16) {
        // The receiver is gone only when the panel is closing.
        let _ = self.wake.try_send(Wake::Cols(usize::from(cols)));
    }
}

/// The texts the layout needs, in the person's language.
struct Words {
    /// The head line of a question.
    question: String,
    /// The head line of an answer.
    answer: String,
    /// The note under an answer the person stopped.
    stopped: String,
    /// The mark of a picture that was sent with a question.
    picture: String,
    /// The line on top while the older turns are on their way.
    loading: String,
}

impl Words {
    /// The texts in the language of the moment.
    fn now() -> Words {
        Words {
            question: t("desktop.conversation.question").to_string(),
            answer: t("desktop.conversation.answer").to_string(),
            stopped: t("chat.stopped").to_string(),
            picture: format!("[{}]", t("chat.image")),
            loading: t("common.loading").to_string(),
        }
    }
}

/// What the layout depends on besides the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Look {
    /// The screen's width in cells.
    width: usize,
    /// The colour behind a question.
    ground: Ground,
    /// Whether these are only the newest turns, read before the front of the session: nothing can be clicked yet.
    partial: bool,
}

/// The colour behind a question for a theme: its page colour with a little of its text colour.
///
/// # Parameters
/// - `theme`: the terminal's colours.
// TEST:conversation_panel::tests[the_ground_lies_between_page_and_text]
fn ground_of(theme: &TerminalTheme) -> Ground {
    let mix = |page: u8, text: u8| {
        (f32::from(page) + (f32::from(text) - f32::from(page)) * GROUND_MIX).round() as u8
    };
    let (page, text) = (theme.bg, theme.fg);
    (
        mix(page.0, text.0),
        mix(page.1, text.1),
        mix(page.2, text.2),
    )
}

/// Lays a part of the conversation out for the terminal: over each block a head line that can be clicked, the questions on
/// a ground of their own and the answers from their Markdown.
///
/// # Parameters
/// - `blocks`: the whole conversation.
/// - `from`: the first block to write (the ones before it are on the screen already).
/// - `look`: the width and the colour behind the questions.
/// - `words`: the texts in the person's language.
///
/// # Returns
/// The bytes for the terminal.
// TEST:conversation_panel::tests[every_question_and_answer_has_a_head_line, a_later_part_continues_the_first, a_picture_is_named]
fn layout(blocks: &[Block], from: usize, look: Look, words: &Words) -> Vec<u8> {
    let Look {
        width,
        ground,
        partial,
    } = look;
    let mut bytes = Vec::new();
    for (at, block) in blocks.iter().enumerate().skip(from) {
        // While the front of the session is missing, a block's place in it is not known: its head line is no link.
        let link = (!partial).then(|| format!("{TURN_LINK}{at}"));
        // The note that an answer was stopped stands below the text of that answer, under one head line.
        let goes_on = at > 0
            && block.kind != Kind::Question
            && blocks[at - 1].kind != Kind::Question
            && blocks[at - 1].entry == block.entry;
        if block.kind == Kind::Question {
            bytes.extend(turn_text::head(
                &words.question,
                link.as_deref(),
                Some(ground),
            ));
        } else if !goes_on {
            bytes.extend(turn_text::head(&words.answer, link.as_deref(), None));
        }
        let part = match block.kind {
            Kind::Question => {
                let mut text = block.text.to_string();
                for _ in 0..block.pictures {
                    if !text.is_empty() {
                        text.push('\n');
                    }
                    text.push_str(&words.picture);
                }
                turn_text::question(&text, width, ground)
            }
            Kind::Answer => turn_text::answer(&block.text, width),
            Kind::Stopped => turn_text::stopped(&words.stopped, width),
            Kind::Failed if block.text.is_empty() => {
                turn_text::failed(&t("manage.error.plain"), width)
            }
            Kind::Failed => {
                turn_text::failed(&tf("manage.error %@", &[&block.text.as_ref()]), width)
            }
        };
        bytes.extend(part);
    }
    bytes
}

/// How many rows the blocks after `last` take: what arrived below the screen while the front of a long session was being
/// fetched.
///
/// # Parameters
/// - `blocks`: the whole conversation.
/// - `last`: the last block on the screen.
/// - `look`, `words`: as for [`layout`].
///
/// # Returns
/// The rows; 0 when `last` is not in `blocks` (the session went to another branch).
// TEST:conversation_panel::tests[rows_that_arrive_below_are_counted]
fn rows_after(blocks: &[Block], last: &Block, look: Look, words: &Words) -> usize {
    blocks
        .iter()
        .rposition(|block| block.entry == last.entry && block.kind == last.kind)
        .map_or(0, |at| {
            layout(blocks, at + 1, look, words)
                .iter()
                .filter(|byte| **byte == b'\n')
                .count()
        })
}

/// Where a page of the conversation begins that ends before the block `end`: whole turns (a question and what follows
/// it), the newest first, until they fill [`PAGE_ROWS`] rows. At least one turn, however long it is.
///
/// # Parameters
/// - `blocks`: the whole conversation.
/// - `end`: the block after the page; the length of `blocks` for the newest page.
/// - `look`, `words`: as for [`layout`], which tells how many rows a turn takes.
///
/// # Returns
/// The page's first block; 0 when everything before `end` fits.
// TEST:conversation_panel::tests[a_page_is_whole_turns]
fn page_start(blocks: &[Block], end: usize, look: Look, words: &Words) -> usize {
    let (mut start, mut rows) = (end, 0);
    while start > 0 && rows < PAGE_ROWS {
        let turn = blocks[..start]
            .iter()
            .rposition(|block| block.kind == Kind::Question)
            .unwrap_or(0);
        // Rows the terminal wraps itself (long code lines) are not counted: the size of a page is only about right.
        let text = layout(&blocks[..start], turn, look, words);
        rows += text.iter().filter(|byte| **byte == b'\n').count();
        start = turn;
    }
    start
}

/// The first block to lay out when the text is written anew.
///
/// # Parameters
/// - `blocks`: the conversation now.
/// - `drawn`: the conversation on the screen; empty when there is none.
/// - `first`: its first block that is laid out.
/// - `left`: the first block the pane's last panel had laid out, when the screen is empty.
/// - `more`: whether the person asked for older turns.
/// - `look`, `words`: as for [`layout`].
///
/// # Returns
/// The block's place.
// TEST:conversation_panel::tests[older_turns_stay_until_the_session_goes_back, older_turns_that_come_late_fill_the_page]
fn first_shown(
    blocks: &[Block],
    drawn: &[Block],
    first: usize,
    left: Option<usize>,
    more: bool,
    look: Look,
    words: &Words,
) -> usize {
    let newest = || page_start(blocks, blocks.len(), look, words);
    let first = if drawn.is_empty() {
        let page = newest();
        left.map_or(page, |left| left.min(page))
    } else {
        // Only which entry it is counts: a compaction changes the marks of old blocks, and the pages stay.
        let at = drawn.get(first).and_then(|was| {
            blocks
                .iter()
                .position(|is| is.entry == was.entry && is.kind == was.kind)
        });
        match at {
            Some(at) if at == first => first,
            // Older turns came in above it (the newest were shown first): the page is filled up with them.
            Some(at) => at.min(newest()),
            // The session went back to a point before what was on the screen.
            None => newest(),
        }
    };
    if more {
        page_start(blocks, first, look, words)
    } else {
        first
    }
}

/// The text for a screen that is written anew: the conversation from `first` on, and over it the line that asks for the
/// older turns, when there are any, or says that they are on their way.
///
/// # Parameters
/// - `blocks`: the whole conversation.
/// - `first`: the first block to write.
/// - `look`, `words`: as for [`layout`].
///
/// # Returns
/// The bytes for the terminal.
// TEST:conversation_panel::tests[the_top_line_counts_the_older_questions]
fn page(blocks: &[Block], first: usize, look: Look, words: &Words) -> Vec<u8> {
    let mut bytes = Vec::new();
    if look.partial && !blocks.is_empty() {
        bytes.extend(turn_text::earlier(&words.loading, None));
    } else if first > 0 {
        let older = blocks[..first]
            .iter()
            .filter(|block| block.kind == Kind::Question)
            .count();
        let text = tf("desktop.conversation.earlier %lld", &[&older]);
        let link = format!("{TURN_LINK}{EARLIER}");
        bytes.extend(turn_text::earlier(&text, Some(&link)));
    }
    bytes.extend(layout(blocks, first, look, words));
    bytes
}

/// Where a scrolled-back screen stands, as a part of the way from the oldest row to the newest page.
///
/// # Parameters
/// - `total`, `offset`, `len`: all rows, the first visible one, and how many are visible.
///
/// # Returns
/// A number from 0 to 1; `None` when the newest rows are on show (then the screen goes on following them).
// TEST:conversation_panel::tests[a_place_survives_a_new_layout]
fn place_of(total: u64, offset: u64, len: u64) -> Option<f64> {
    let last = total.saturating_sub(len);
    (offset < last).then(|| offset as f64 / last as f64)
}

/// The first visible row for a place in a screen that was laid out anew.
///
/// # Parameters
/// - `place`: the answer of [`place_of`] before the new layout.
/// - `total`, `len`: all rows now, and how many are visible.
// TEST:conversation_panel::tests[a_place_survives_a_new_layout]
fn row_at(place: f64, total: u64, len: u64) -> usize {
    (place * total.saturating_sub(len) as f64).round() as usize
}

/// The panel (see the module's text).
pub struct ConversationPanel {
    /// The pane's address: its status dot fades in step with the pane's other dots.
    address: String,
    /// Where the agent's sessions are: this computer, or the pane's machine.
    files: Files,
    /// The pane's working folder (on another machine as the core reports it).
    folder: PathBuf,
    /// What is on show.
    stage: Stage,
    /// The window's colours.
    palette: Palette,
    /// The terminal's colours.
    theme: TerminalTheme,
    /// The terminal text size in points.
    font_size: f32,
    /// Whether the agent is working on an answer: the file gets it only when it is finished, so the panel says so.
    working: bool,
    /// Where the pane's last panel was scrolled to, until the first session is on show.
    start: Option<Place>,
    /// Turns the backend's answers into steps.
    follower: Follower,
    /// Names the connection that is asked; `None` while none can be.
    source: Option<usize>,
    /// Asks the backend; a new one replaces and ends the old one.
    _asking: Option<Task<()>>,
    /// Reads the list or follows the file; a new one replaces and ends the old one.
    _task: Option<Task<()>>,
}

impl EventEmitter<PanelEvent> for ConversationPanel {}

impl ConversationPanel {
    /// Opens the panel of a pane.
    ///
    /// # Parameters
    /// - `address`: the pane's address.
    /// - `files`: where the pane's session files are.
    /// - `folder`: the pane's working folder (absolute on this computer).
    /// - `start`: where the pane's last panel was scrolled to (see [`Self::place`]); it counts only for the same session.
    /// - `source`: the pane's backend, when it can tell the session (see [`Self::set_source`]).
    /// - `palette`, `theme`: the window's and the terminal's colours.
    /// - `font_size`: the terminal text size in points.
    /// - `cx`: the panel's context.
    #[allow(clippy::too_many_arguments)] // Every one is a plain fact of the window; a struct would only rename them.
    pub fn new(
        address: String,
        files: Files,
        folder: PathBuf,
        start: Option<Place>,
        source: Option<(usize, Ask)>,
        palette: Palette,
        theme: TerminalTheme,
        font_size: f32,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut panel = ConversationPanel {
            address,
            files,
            folder,
            stage: Stage::Looking,
            palette,
            theme,
            font_size,
            working: false,
            start,
            follower: Follower::default(),
            source: None,
            _asking: None,
            _task: None,
        };
        panel.listen(source, cx);
        panel
    }

    /// Says which backend can tell the pane's session. Called at every frame; only another connection (a reconnect, an agent
    /// that ended or started) changes anything.
    ///
    /// # Parameters
    /// - `key`: names the connection; `None` when there is none to ask, or no agent whose sessions are known in the pane.
    /// - `ask`: makes the question, called only for a new key.
    /// - `cx`: the panel's context.
    pub fn set_source(
        &mut self,
        key: Option<usize>,
        ask: impl FnOnce() -> Ask,
        cx: &mut Context<Self>,
    ) {
        if self.source != key {
            self.listen(key.map(|key| (key, ask())), cx);
        }
    }

    /// Where the panel's sessions are.
    pub fn files(&self) -> &Files {
        &self.files
    }

    /// Goes on over the pane's connection of the moment; only a panel of another machine has a use for it. Called at
    /// every frame.
    ///
    /// # Parameters
    /// - `handle`: the pane's connection.
    pub fn renew(&self, handle: Handle) {
        self.files.renew(handle);
    }

    /// Asks a backend from now on, or nobody.
    ///
    /// # Parameters
    /// - `source`: the connection's key and the question.
    /// - `cx`: the panel's context.
    fn listen(&mut self, source: Option<(usize, Ask)>, cx: &mut Context<Self>) {
        self.follower.pause();
        let Some((key, ask)) = source else {
            self.source = None;
            self._asking = None;
            // Without anybody to ask the panel must not wait for the first answer.
            self.hear(Told::Unknown, cx);
            return;
        };
        self.source = Some(key);
        self._asking = Some(cx.spawn(async move |this, cx| {
            loop {
                let ask = Arc::clone(&ask);
                let told = cx.background_executor().spawn(async move { ask() }).await;
                if this.update(cx, |panel, cx| panel.hear(told, cx)).is_err() {
                    return;
                }
                cx.background_executor().timer(ASK_POLL).await;
            }
        }));
    }

    /// Takes an answer about the pane's session and shows what follows from it.
    ///
    /// # Parameters
    /// - `told`: the answer.
    /// - `cx`: the panel's context.
    // TEST:session_ask::tests (the rules)
    fn hear(&mut self, told: Told, cx: &mut Context<Self>) {
        let step = self.follower.hear(told);
        match step {
            Step::Stay => {}
            // An earlier choice is not used: the pane may show another session by now, and nobody can say so.
            Step::Guess => self.look(true, cx),
            Step::List => self.look(false, cx),
            Step::Fresh => {
                // The person may have gone to the list meanwhile, which stays.
                if let Stage::Follow(follow) = &mut self.stage {
                    follow.title = String::new();
                    follow.state = FileState::Empty;
                    follow.kept = None;
                    self._task = None;
                    cx.notify();
                }
            }
            Step::Show(path) => self.follow(path, String::new(), cx),
        }
    }

    /// Where the panel is scrolled to, to be kept while it is closed.
    ///
    /// # Parameters
    /// - `cx`: the application.
    ///
    /// # Returns
    /// The place; `None` when the newest rows are on show, which a new panel shows anyway.
    pub fn place(&self, cx: &App) -> Option<Place> {
        let Stage::Follow(follow) = &self.stage else {
            return self.start.clone();
        };
        // A place in the newest turns alone means nothing in the whole text.
        if follow.state != FileState::Filled || follow.drawn.is_empty() || follow.partial {
            return follow.kept.clone();
        }
        let vt = &follow.screen.view.read(cx).vt;
        let bar = vt.scrollbar();
        place_of(bar.total, bar.offset, bar.len).map(|part| Place {
            path: follow.path.clone(),
            cols: usize::from(vt.cols),
            first: follow.first,
            row: bar.offset as usize,
            part,
        })
    }

    /// Takes a click on a line of the panel's own: on a head line the window is asked to move the agent's screen there, on
    /// the top line older turns are laid out.
    ///
    /// # Parameters
    /// - `address`: the line's address.
    /// - `cx`: the panel's context.
    fn clicked(&self, address: &str, cx: &mut Context<Self>) {
        let (Stage::Follow(follow), Some(rest)) = (&self.stage, address.strip_prefix(TURN_LINK))
        else {
            return;
        };
        if rest == EARLIER {
            // The receiver is gone only when the panel is closing.
            let _ = follow.screen.tell.try_send(Wake::Earlier);
        } else if let Ok(at) = rest.parse() {
            cx.emit(PanelEvent::Jump(Arc::clone(&follow.drawn), at));
        }
    }

    /// Takes the window's colours after a change of theme.
    ///
    /// # Parameters
    /// - `palette`, `theme`: the window's and the terminal's colours.
    /// - `cx`: the panel's context.
    pub fn set_theme(&mut self, palette: Palette, theme: TerminalTheme, cx: &mut Context<Self>) {
        if let Stage::Follow(follow) = &self.stage {
            let theme = theme.clone();
            let view = &follow.screen.view;
            view.update(cx, |view, cx| view.set_theme(theme, cx));
        }
        self.palette = palette;
        self.theme = theme;
        cx.notify();
    }

    /// Takes the terminal text size after a change; the text is laid out anew when the columns change with it.
    ///
    /// # Parameters
    /// - `size`: points.
    /// - `cx`: the panel's context.
    pub fn set_font_size(&mut self, size: f32, cx: &mut Context<Self>) {
        if let Stage::Follow(follow) = &self.stage {
            let view = &follow.screen.view;
            view.update(cx, |view, cx| view.set_font_size(size, cx));
        }
        self.font_size = size;
        cx.notify();
    }

    /// Says whether the agent is working. Called at every frame; only a change asks for a redraw.
    ///
    /// # Parameters
    /// - `working`: whether it is.
    /// - `cx`: the panel's context.
    pub fn set_working(&mut self, working: bool, cx: &mut Context<Self>) {
        if self.working != working {
            self.working = working;
            cx.notify();
        }
    }

    /// Looks for the sessions of the folder and goes on looking while the list is on show.
    ///
    /// # Parameters
    /// - `open_single`: whether a session that is the only one is opened at once. Not after the person asked for the list.
    /// - `cx`: the panel's context.
    fn look(&mut self, open_single: bool, cx: &mut Context<Self>) {
        self.stage = Stage::Looking;
        self._task = Some(cx.spawn(async move |this, cx| {
            loop {
                let Ok((files, folder)) =
                    this.read_with(cx, |panel, _| (panel.files.clone(), panel.folder.clone()))
                else {
                    return;
                };
                let pause = if files.is_remote() {
                    REMOTE_LIST_POLL
                } else {
                    LIST_POLL
                };
                let found = cx
                    .background_executor()
                    .spawn(async move { files.list(&folder) })
                    .await;
                let shown = this.update(cx, |panel, cx| {
                    match found {
                        Ok(mut found) if open_single && found.len() == 1 => {
                            let only = found.remove(0);
                            // This replaces the task that is running here: it ends at its next wait.
                            panel.follow(only.path, only.title, cx);
                            return;
                        }
                        Ok(found) => panel.stage = Stage::Choose(found),
                        // A list that was there stays through a call that failed.
                        Err(_) if matches!(panel.stage, Stage::Choose(_)) => {}
                        Err(_) => panel.stage = Stage::Unreachable,
                    }
                    cx.notify();
                });
                if shown.is_err() {
                    return;
                }
                cx.background_executor().timer(pause).await;
            }
        }));
        cx.notify();
    }

    /// Shows a session and follows its file.
    ///
    /// # Parameters
    /// - `path`: the session file.
    /// - `title`: its name or first question, empty when it is not known.
    /// - `cx`: the panel's context.
    fn follow(&mut self, path: PathBuf, title: String, cx: &mut Context<Self>) {
        let screen = match std::mem::replace(&mut self.stage, Stage::Looking) {
            Stage::Follow(follow) => follow.screen,
            _ => self.new_screen(cx),
        };
        // A terminal that was on show before knows its width; a new one tells it at its first paint.
        let cols = screen.view.read(cx).vt.cols;
        let width = if cols == START.0 {
            0
        } else {
            usize::from(cols)
        };
        // The place belongs to the first session on show, or to none.
        let start = self.start.take().filter(|place| place.path == path);
        let wakes = screen.wakes.clone();
        let pause = if self.files.is_remote() {
            REMOTE_POLL
        } else {
            POLL
        };
        let reader = self.files.reader(path.clone());
        let kept = start.clone();
        self._task = Some(Self::read_on(reader, pause, wakes, width, start, cx));
        self.stage = Stage::Follow(Follow {
            path,
            drawn: Arc::default(),
            first: 0,
            screen,
            title,
            state: FileState::Loading,
            partial: false,
            kept,
        });
        cx.notify();
    }

    /// Makes the panel's terminal, which no program is behind.
    ///
    /// # Parameters
    /// - `cx`: the panel's context.
    fn new_screen(&self, cx: &mut Context<Self>) -> Screen {
        let (tell, wakes) = async_channel::unbounded();
        let wake = tell.clone();
        let font = GridFont {
            family: fonts::FAMILY,
            size: self.font_size,
        };
        let theme = self.theme.clone();
        // A path in an answer of another machine names a file over there: only addresses open then.
        let remote = self.files.is_remote();
        let folder = (!remote).then(|| self.folder.clone());
        let view = cx.new(|cx| {
            let io: Rc<dyn TerminalIo> = Rc::new(NoProgram { wake });
            let mut vt = Vt::new(START.0, START.1);
            vt.set_scrollback(KEPT_ROWS, KEPT_BYTES);
            let mut view = TerminalView::new(vt, io, font, PADDING, cx);
            view.set_theme(theme, cx);
            // A path in an answer opens like one in the pane itself.
            view.set_link_context(folder, remote);
            view.set_own_links(TURN_LINK);
            view.feed(HIDE_CURSOR, cx);
            view
        });
        let copied = cx.subscribe(&view, |_, _, _: &Copied, cx| cx.emit(PanelEvent::Copied));
        let clicked = cx.subscribe(&view, |panel, _, OwnLinkClicked(address), cx| {
            panel.clicked(address, cx);
        });
        Screen {
            view,
            wakes,
            tell,
            _copied: copied,
            _clicked: clicked,
        }
    }

    /// Reads a session file for as long as it is on show, and keeps the terminal's text in step with the file and with
    /// the terminal's width. One task does both, so a layout for an old width can never land after a newer one.
    ///
    /// # Parameters
    /// - `reader`: reads the session file.
    /// - `pause`: how long between two looks at it.
    /// - `wakes`: the terminal's number of columns after every change, and the asking for older turns.
    /// - `width`: its number of columns now, 0 when it was not drawn yet.
    /// - `start`: where to scroll to once the text is there; `None` for the newest rows.
    /// - `cx`: the panel's context.
    fn read_on(
        mut reader: Reader,
        pause: Duration,
        wakes: async_channel::Receiver<Wake>,
        mut width: usize,
        mut start: Option<Place>,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        cx.spawn(async move |this, cx| {
            // Entries that came in while parts of the file were still missing.
            let mut unshown = false;
            // The conversation as the file has it, and as it is on the screen (with the look it was laid out for).
            let mut blocks: Arc<Vec<Block>> = Arc::default();
            // Whether `blocks` are only the newest turns of a long session whose front is still on its way.
            let mut partial = false;
            let mut drawn: Arc<Vec<Block>> = Arc::default();
            let mut drawn_look: Option<Look> = None;
            // The first block that is laid out, and whether the person asked for older ones.
            let mut first = 0;
            let mut more = false;
            // How the last look at the file went.
            let mut state = FileState::Loading;
            // Whether this turn looks at the file. Not when the panel has just asked for another layout of what is there:
            // that is not to wait for the next part from another machine.
            let mut look_at_file = true;
            loop {
                if look_at_file {
                    // The newest turns alone are shown only to someone who has no place in the whole text to go back to.
                    let early = start.is_none() && blocks.is_empty();
                    let (back, read, left) = cx
                        .background_executor()
                        .spawn(async move {
                            let changed = reader.poll();
                            unshown |= matches!(changed, Ok(true));
                            // With parts missing, only the end of the file says which branch is the last one.
                            let show = !reader.more() || (early && reader.partial());
                            let news = (changed.is_ok() && unshown && show).then(|| {
                                unshown = false;
                                (reader.blocks(), reader.partial())
                            });
                            (reader, changed.map(|_| news), unshown)
                        })
                        .await;
                    reader = back;
                    unshown = left;
                    state = match read {
                        // A call to another machine can fail for a moment: what is on show stays.
                        Err(_) if blocks.is_empty() => FileState::Unreadable,
                        Err(_) => FileState::Filled,
                        Ok(news) => {
                            if let Some((news, newest_only)) = news {
                                blocks = Arc::new(news);
                                partial = newest_only;
                            }
                            if !blocks.is_empty() {
                                FileState::Filled
                            } else if reader.more() {
                                FileState::Loading
                            } else {
                                FileState::Empty
                            }
                        }
                    };
                }
                // The first of the newest turns is not the first of the session.
                let title = blocks
                    .first()
                    .filter(|_| !partial)
                    .map(|block| Arc::clone(&block.text));
                let Ok(ground) = this.update(cx, |panel, cx| {
                    panel.took(state, title.as_deref(), cx);
                    ground_of(&panel.theme)
                }) else {
                    return;
                };
                let look = Look {
                    width,
                    ground,
                    partial,
                };
                if width > 0 && (drawn_look != Some(look) || blocks != drawn || more) {
                    let asked = std::mem::take(&mut more);
                    // The older turns of a long session came in above the newest ones that were shown.
                    let filled = drawn_look.is_some_and(|was| was.partial && !partial);
                    // New text goes on below what is there. Everything is written anew for another width or theme, when
                    // older turns were asked for, or when the session went back to an earlier point.
                    let anew = asked
                        || drawn_look != Some(look)
                        || drawn.is_empty()
                        || !blocks.starts_with(&drawn);
                    let left = start.as_ref().filter(|_| drawn.is_empty());
                    let (part, shown, words) =
                        (Arc::clone(&blocks), Arc::clone(&drawn), Words::now());
                    let left_first = left.map(|place| place.first);
                    let (bytes, new_first, added) = cx
                        .background_executor()
                        .spawn(async move {
                            if anew {
                                let first = first_shown(
                                    &part, &shown, first, left_first, asked, look, &words,
                                );
                                // Turns that came in below while the older ones were being fetched.
                                let added = shown
                                    .last()
                                    .filter(|_| filled)
                                    .map_or(0, |last| rows_after(&part, last, look, &words));
                                (page(&part, first, look, &words), first, added)
                            } else {
                                (layout(&part, shown.len(), look, &words), first, 0)
                            }
                        })
                        .await;
                    first = new_first;
                    // Older turns above must not move what the person looks at: the place is counted from the end.
                    let keep_end = filled || (asked && drawn_look == Some(look));
                    let Ok((place, from_end)) = this.update(cx, |panel, cx| {
                        let mut from_end = None;
                        if let Stage::Follow(follow) = &mut panel.stage {
                            follow.drawn = Arc::clone(&blocks);
                            follow.first = first;
                            follow.partial = partial;
                            if !blocks.is_empty() {
                                follow.kept = None;
                            }
                            let bar = follow.screen.view.read(cx).vt.scrollbar();
                            from_end = keep_end.then(|| {
                                let below = (bar.total - bar.offset) as usize;
                                // A screen that follows the newest rows goes on following them; one that is scrolled
                                // back keeps its text, above whatever arrived meanwhile.
                                if below > bar.len as usize {
                                    below + added
                                } else {
                                    below
                                }
                            });
                        }
                        (panel.write(&bytes, anew, cx), from_end)
                    }) else {
                        return;
                    };
                    let target = if !drawn.is_empty() {
                        from_end.map(Target::FromEnd).or(place.map(Target::Part))
                    } else {
                        // The first text: where the last panel was left. The place in the text of another session means
                        // nothing in this one: start at the newest rows.
                        let left = start.as_ref().map(|start| start.target(width));
                        // The place is used once, by the first text that there is.
                        if !blocks.is_empty() {
                            start = None;
                        }
                        left.or(place.map(|_| Target::Part(1.0)))
                    };
                    drawn = Arc::clone(&blocks);
                    drawn_look = Some(look);
                    if let Some(target) = target {
                        // A long text is taken in over several turns; the row is only right once all of it is there.
                        while let Ok(false) =
                            this.update(cx, |panel, cx| panel.scroll_to(target, cx))
                        {
                            cx.background_executor().timer(CATCH_UP).await;
                        }
                    }
                }
                // While parts are missing the next one is fetched at once; what woke the task is taken first. Text that waits
                // for the panel to tell its width is drawn before that: the width comes with the first frame.
                let woken = if reader.more() && (width > 0 || blocks.is_empty()) {
                    wakes.try_recv().ok().map(Ok).ok_or(())
                } else {
                    wakes
                        .recv()
                        .with_timeout(pause, cx.background_executor())
                        .await
                        .map_err(drop)
                };
                look_at_file = true;
                match woken {
                    Ok(Ok(wake)) => {
                        // What was asked for is laid out first.
                        look_at_file = false;
                        let mut cols = None;
                        for wake in std::iter::once(wake)
                            .chain(std::iter::from_fn(|| wakes.try_recv().ok()))
                        {
                            match wake {
                                Wake::Cols(now) => cols = Some(now),
                                Wake::Earlier => more = true,
                            }
                        }
                        if let Some(cols) = cols {
                            width = cols;
                            if drawn_look.is_some_and(|look| look.width == width) {
                                // Only the height changed: a word from the "program" ends the terminal's wait for a
                                // redraw.
                                let _ = this.update(cx, |panel, cx| panel.write(&[], false, cx));
                            }
                        }
                    }
                    // The terminal is gone, and the panel's stage with it.
                    Ok(Err(_)) => return,
                    Err(()) => {}
                }
            }
        })
    }

    /// Notes what a look at the session file gave.
    ///
    /// # Parameters
    /// - `state`: how it went.
    /// - `first`: the first text of the conversation: the title, when the session has no other.
    /// - `cx`: the panel's context.
    fn took(&mut self, state: FileState, first: Option<&str>, cx: &mut Context<Self>) {
        let Stage::Follow(follow) = &mut self.stage else {
            return;
        };
        if follow.title.is_empty()
            && let Some(first) = first
        {
            follow.title = conversation::one_line(first);
            cx.notify();
        }
        if follow.state != state {
            follow.state = state;
            cx.notify();
        }
    }

    /// Writes laid-out text to the terminal.
    ///
    /// # Parameters
    /// - `bytes`: the text; empty only ends the terminal's wait for a redraw.
    /// - `anew`: whether it replaces what is there.
    /// - `cx`: the panel's context.
    ///
    /// # Returns
    /// Where the screen stood when text it was scrolled back in was replaced: the place to go back to.
    fn write(&mut self, bytes: &[u8], anew: bool, cx: &mut Context<Self>) -> Option<f64> {
        let Stage::Follow(follow) = &self.stage else {
            return None;
        };
        follow.screen.view.update(cx, |view, cx| {
            let bar = view.vt.scrollbar();
            let place = place_of(bar.total, bar.offset, bar.len).filter(|_| anew);
            let mut all = Vec::with_capacity(CLEAR.len() + bytes.len() + HIDE_CURSOR.len());
            if anew {
                all.extend_from_slice(CLEAR);
            }
            all.extend_from_slice(bytes);
            all.extend_from_slice(HIDE_CURSOR);
            view.feed(all, cx);
            place
        })
    }

    /// Scrolls the terminal back to a place in the new layout.
    ///
    /// # Parameters
    /// - `target`: the place.
    /// - `cx`: the panel's context.
    ///
    /// # Returns
    /// `false` when the terminal has not taken in all of its text yet: ask again.
    fn scroll_to(&mut self, target: Target, cx: &mut Context<Self>) -> bool {
        let Stage::Follow(follow) = &self.stage else {
            return true;
        };
        follow.screen.view.update(cx, |view, cx| {
            if !view.caught_up() {
                return false;
            }
            let bar = view.vt.scrollbar();
            view.vt.scroll_to_row(match target {
                Target::Row(row) => row,
                Target::Part(place) => row_at(place, bar.total, bar.len),
                Target::FromEnd(rows) => (bar.total as usize).saturating_sub(rows),
            });
            cx.notify();
            true
        })
    }

    /// The line on top: what the panel is, which session it shows, and the buttons.
    ///
    /// # Parameters
    /// - `cx`: the panel's context (the click handlers).
    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = &self.palette;
        let follow = match &self.stage {
            Stage::Follow(follow) => Some(follow),
            _ => None,
        };
        let title = follow
            .map(|follow| SharedString::from(follow.title.clone()))
            .filter(|title| !title.is_empty());
        h_flex()
            .flex_none()
            .gap_1()
            .pl_2()
            .pr_1()
            .py_0p5()
            .items_center()
            .border_b_1()
            .border_color(p.border)
            .bg(p.chrome)
            .text_xs()
            .text_color(p.muted)
            .when(follow.is_some(), |line| {
                line.child(
                    Button::new("conversation-other")
                        .ghost()
                        .xsmall()
                        .icon(IconName::ArrowLeft)
                        .tooltip(t("desktop.conversation.other"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.emit(PanelEvent::Listed);
                            this.look(false, cx);
                        })),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(title.unwrap_or_else(|| t("desktop.conversation.title"))),
            )
            .child(
                Button::new("conversation-close")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Close)
                    .tooltip(t("common.close"))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(PanelEvent::Close))),
            )
    }

    /// A sentence in the middle of the panel, for when there is no conversation to show.
    ///
    /// # Parameters
    /// - `text`: the sentence.
    fn sentence(&self, text: SharedString) -> Div {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p_4()
            .text_sm()
            .text_center()
            .text_color(self.palette.muted)
            .child(text)
    }

    /// The list of sessions to choose from.
    ///
    /// # Parameters
    /// - `found`: the sessions, the newest first.
    /// - `cx`: the panel's context (the click handlers).
    fn list(&self, found: &[Listed], cx: &mut Context<Self>) -> AnyElement {
        if found.is_empty() {
            return self
                .sentence(t("desktop.conversation.none"))
                .into_any_element();
        }
        let p = &self.palette;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_millis() as u64);
        let rows = found.iter().enumerate().map(|(at, listed)| {
            let title = if listed.title.is_empty() {
                t("desktop.conversation.untitled")
            } else {
                SharedString::from(listed.title.clone())
            };
            let (path, name) = (listed.path.clone(), listed.title.clone());
            h_flex()
                .id(("conversation-session", at))
                .gap_2()
                .px_3()
                .py_1p5()
                .items_start()
                .border_b_1()
                .border_color(p.border)
                .cursor_pointer()
                .hover(|s| s.bg(p.hover))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.follow(path.clone(), name.clone(), cx);
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .line_clamp(2)
                        .text_color(p.foreground)
                        .child(title),
                )
                .children(age_text(now, listed.modified_ms).map(|age| {
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(p.muted)
                        .child(SharedString::from(age))
                }))
        });
        v_flex()
            .size_full()
            .text_sm()
            .child(
                div()
                    .flex_none()
                    .px_3()
                    .py_2()
                    .text_xs()
                    .text_color(p.muted)
                    .child(t("desktop.conversation.choose")),
            )
            .child(
                div()
                    .id("conversation-sessions")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .border_t_1()
                    .border_color(p.border)
                    .children(rows),
            )
            .into_any_element()
    }
}

impl Render for ConversationPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette.clone();
        let header = self.header(cx).into_any_element();
        let body = match &self.stage {
            Stage::Looking => self.sentence(t("common.loading")).into_any_element(),
            Stage::Choose(found) => self.list(found, cx),
            Stage::Unreachable => self
                .sentence(t("desktop.conversation.unreadable"))
                .into_any_element(),
            Stage::Follow(follow) => {
                let hint = match follow.state {
                    FileState::Filled => None,
                    FileState::Loading => Some(t("common.loading")),
                    FileState::Empty => Some(t("chat.empty")),
                    FileState::Unreadable => Some(t("desktop.conversation.unreadable")),
                };
                // The terminal is drawn under a hint too: it has to be on screen once to know its size.
                div()
                    .size_full()
                    .relative()
                    .child(follow.screen.view.clone())
                    .children(hint.map(|text| {
                        div()
                            .absolute()
                            .inset_0()
                            .bg(p.background)
                            .child(self.sentence(text))
                    }))
                    .into_any_element()
            }
        };
        // An answer reaches the file only when it is finished: this line tells that one is being written.
        let working = (self.working && matches!(self.stage, Stage::Follow(_))).then(|| {
            h_flex()
                .flex_none()
                .gap_2()
                .px_2()
                .py_1()
                .items_center()
                .border_t_1()
                .border_color(p.border)
                .text_xs()
                .text_color(p.muted)
                .child(status_dot_fading(
                    &self.address,
                    p.working,
                    DotLook::Blinking,
                ))
                .child(t("common.working"))
        });
        v_flex()
            .id("conversation-panel")
            .size_full()
            .overflow_hidden()
            .bg(p.background)
            .border_1()
            .border_color(p.border)
            .text_color(p.foreground)
            // Esc closes the panel while it has the keyboard (after a click in it); a press in the pane is the agent's.
            .capture_key_down(cx.listener(|_, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" && !ev.keystroke.modifiers.modified() {
                    cx.stop_propagation();
                    cx.emit(PanelEvent::Close);
                }
            }))
            .child(header)
            .child(div().flex_1().min_h_0().w_full().child(body))
            .children(working)
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: the toolkit's glob import would put its own `test` attribute in place of the standard one.
    use super::{
        CLEAR, KEPT_BYTES, KEPT_ROWS, Look, PAGE_ROWS, Place, START, TURN_LINK, Target, Words,
        first_shown, ground_of, layout, page, page_start, place_of, row_at, rows_after,
    };
    use crate::conversation::{Block, Kind};
    use dogr_term::vt::{Rgb, Theme, Vt};
    use std::path::PathBuf;
    use std::sync::Arc;

    /// A width of 40 cells and some ground.
    const LOOK: Look = Look {
        width: 40,
        ground: (1, 2, 3),
        partial: false,
    };

    /// A block of a conversation, each kind from an entry of its own.
    fn block(kind: Kind, text: &str, pictures: usize) -> Block {
        Block {
            entry: Arc::from(format!("{kind:?} {text}")),
            kind,
            text: Arc::from(text),
            pictures,
            mark: None,
        }
    }

    /// Fixed words, so the tests do not depend on the language.
    fn words() -> Words {
        Words {
            question: "Question".to_owned(),
            answer: "Answer".to_owned(),
            stopped: "Stopped".to_owned(),
            picture: "[Image]".to_owned(),
            loading: "Loading...".to_owned(),
        }
    }

    /// The text of laid-out bytes, without the colours.
    fn plain(bytes: &[u8]) -> String {
        let text = String::from_utf8(bytes.to_vec()).unwrap();
        let mut out = String::new();
        let mut rest = text.chars();
        while let Some(c) = rest.next() {
            if c != '\x1b' {
                out.push(c);
            } else if rest.next() == Some(']') {
                // A link: up to its end (ESC and a backslash).
                rest.by_ref().find(|c| *c == '\\');
            } else {
                // A look: up to its letter.
                rest.by_ref().find(|c| c.is_ascii_alphabetic());
            }
        }
        out
    }

    #[test]
    fn every_question_and_answer_has_a_head_line() {
        let mut blocks = [
            block(Kind::Question, "One", 0),
            block(Kind::Answer, "First", 0),
            block(Kind::Question, "Two", 0),
            block(Kind::Answer, "Half", 0),
            block(Kind::Stopped, "", 0),
            block(Kind::Question, "Three", 0),
            block(Kind::Stopped, "", 0),
        ];
        // The stop of an answer that had begun belongs to that answer.
        blocks[4].entry = Arc::clone(&blocks[3].entry);
        let bytes = layout(&blocks, 0, LOOK, &words());
        let text = plain(&bytes);
        assert!(
            text.starts_with("← Question\r\nOne\r\n\r\n← Answer\r\nFirst"),
            "{text}"
        );
        assert_eq!(text.matches("← Question").count(), 3, "{text}");
        assert_eq!(text.matches("← Answer").count(), 3, "{text}");
        assert_eq!(text.matches("Stopped").count(), 2, "{text}");
        // Each head line names its block.
        let raw = String::from_utf8(bytes).unwrap();
        for at in [0, 1, 2, 3, 5, 6] {
            assert!(raw.contains(&format!("]8;;dogr-turn:{at}\x1b")), "{at}");
        }
    }

    #[test]
    fn the_ground_lies_between_page_and_text() {
        let (page, text) = (Rgb(20, 24, 30), Rgb(220, 210, 200));
        let theme = Theme {
            fg: text,
            bg: page,
            cursor: text,
            selection_bg: page,
            palette16: [text; 16],
            minimum_contrast: 1.0,
        };
        let ground = ground_of(&theme);
        assert_ne!(ground, (page.0, page.1, page.2));
        assert!((page.0.min(text.0)..=page.0.max(text.0)).contains(&ground.0));
        assert!(page.0.abs_diff(ground.0) < text.0.abs_diff(ground.0));
    }

    #[test]
    fn a_closed_panel_comes_back_to_its_row() {
        let place = Place {
            path: PathBuf::from("/s"),
            cols: 40,
            first: 0,
            row: 12,
            part: 0.5,
        };
        assert_eq!(place.target(40), Target::Row(12));
        assert_eq!(place.target(60), Target::Part(0.5));
    }

    #[test]
    fn a_later_part_continues_the_first() {
        let blocks = [
            block(Kind::Question, "One", 0),
            block(Kind::Answer, "First", 0),
            block(Kind::Question, "Two", 0),
            block(Kind::Answer, "Second", 0),
        ];
        let mut pieces = layout(&blocks[..2], 0, LOOK, &words());
        pieces.extend(layout(&blocks, 2, LOOK, &words()));
        assert_eq!(pieces, layout(&blocks, 0, LOOK, &words()));
    }

    #[test]
    fn a_picture_is_named() {
        let blocks = [
            block(Kind::Question, "Look", 1),
            block(Kind::Question, "", 2),
        ];
        let text = plain(&layout(&blocks, 0, LOOK, &words()));
        assert_eq!(text.matches("[Image]").count(), 3, "{text}");
    }

    #[test]
    fn a_place_survives_a_new_layout() {
        // At the newest rows, and with nothing to scroll, the screen just follows.
        assert_eq!(place_of(100, 80, 20), None);
        assert_eq!(place_of(20, 0, 20), None);
        assert_eq!(place_of(5, 0, 20), None);
        // Half way up stays half way up when the text got twice as long.
        let place = place_of(120, 50, 20).unwrap();
        assert_eq!(row_at(place, 220, 20), 100);
        // The oldest row stays the oldest row.
        assert_eq!(row_at(place_of(120, 0, 20).unwrap(), 220, 20), 0);
        // A text that fits now has no place to go to.
        assert_eq!(row_at(place, 10, 20), 0);
    }

    #[test]
    fn writing_anew_leaves_nothing_of_the_old_text() {
        let mut vt = Vt::new(START.0, START.1);
        vt.resize(40, 5, 8, 16);
        let long: Vec<Block> = (0..30)
            .map(|n| block(Kind::Question, &format!("Question {n}"), 0))
            .collect();
        vt.write(&layout(&long, 0, LOOK, &words()));
        assert!(vt.scrollbar().total > 60);
        vt.write(CLEAR);
        let short = [block(Kind::Question, "One", 0)];
        vt.write(&layout(&short, 0, LOOK, &words()));
        assert_eq!(vt.scrollbar().total, 5);
    }

    /// `turns` questions, each with an answer of 100 rows (and its head lines and spaces around them).
    fn long(turns: usize) -> Vec<Block> {
        let answer = "- item\n".repeat(100);
        (0..turns)
            .flat_map(|n| {
                [
                    block(Kind::Question, &format!("Question {n}"), 0),
                    block(Kind::Answer, &format!("Answer {n}\n\n{answer}"), 0),
                ]
            })
            .collect()
    }

    /// How many rows a text for the terminal has.
    fn rows(bytes: &[u8]) -> usize {
        bytes.iter().filter(|byte| **byte == b'\n').count()
    }

    #[test]
    fn a_page_is_whole_turns() {
        let blocks = long(60);
        let start = page_start(&blocks, blocks.len(), LOOK, &words());
        assert_eq!(blocks[start].kind, Kind::Question);
        // Full, and not more than one turn over.
        assert!(rows(&layout(&blocks, start, LOOK, &words())) >= PAGE_ROWS);
        assert!(rows(&layout(&blocks, start + 2, LOOK, &words())) < PAGE_ROWS);
        // The page before it ends where this one begins.
        assert!(page_start(&blocks, start, LOOK, &words()) < start);
        // Everything fits: from the beginning. And a turn longer than a page is taken whole.
        assert_eq!(page_start(&long(3), 6, LOOK, &words()), 0);
        let huge = [
            block(Kind::Question, "Short", 0),
            block(Kind::Question, "Long", 0),
            block(Kind::Answer, &"- item\n".repeat(PAGE_ROWS * 2), 0),
        ];
        assert_eq!(page_start(&huge, 3, LOOK, &words()), 1);
        assert_eq!(page_start(&[], 0, LOOK, &words()), 0);
    }

    #[test]
    fn older_turns_that_come_late_fill_the_page() {
        let whole = long(60);
        let newest = page_start(&whole, whole.len(), LOOK, &words());
        let filled =
            |from: usize| first_shown(&whole, &whole[from..], 0, None, false, LOOK, &words());
        // Only two turns had come from the end of the file: the page is filled up above them.
        assert_eq!(filled(whole.len() - 4), newest);
        // More than a page had come: all of it stays.
        assert_eq!(filled(newest - 4), newest - 4);
    }

    #[test]
    fn the_newest_turns_alone_offer_nothing_to_click() {
        let blocks = long(3);
        let look = Look {
            partial: true,
            ..LOOK
        };
        let bytes = page(&blocks, 0, look, &words());
        assert!(plain(&bytes).starts_with("↑ Loading..."));
        assert!(!String::from_utf8(bytes).unwrap().contains(TURN_LINK));
        // With the whole session the same lines are links.
        let whole = String::from_utf8(page(&blocks, 0, LOOK, &words())).unwrap();
        assert!(whole.contains(TURN_LINK));
        assert!(page(&[], 0, look, &words()).is_empty());
    }

    #[test]
    fn rows_that_arrive_below_are_counted() {
        let blocks = long(5);
        let before = &blocks[..6];
        let grown =
            rows(&layout(&blocks, 0, LOOK, &words())) - rows(&layout(before, 0, LOOK, &words()));
        assert_eq!(rows_after(&blocks, &before[5], LOOK, &words()), grown);
        assert_eq!(rows_after(&blocks, &blocks[9], LOOK, &words()), 0);
        // A block that is gone (another branch) counts as nothing new.
        let gone = block(Kind::Question, "gone", 0);
        let gone = Block {
            entry: "elsewhere".into(),
            ..gone
        };
        assert_eq!(rows_after(&blocks, &gone, LOOK, &words()), 0);
    }

    #[test]
    fn older_turns_stay_until_the_session_goes_back() {
        let blocks = long(60);
        let newest = page_start(&blocks, blocks.len(), LOOK, &words());
        let older = page_start(&blocks, newest, LOOK, &words());
        let shown = |drawn: &[Block], first, left, more| {
            first_shown(&blocks, drawn, first, left, more, LOOK, &words())
        };
        // An empty screen: the newest page, or where the last panel had got to.
        assert_eq!(shown(&[], 0, None, false), newest);
        assert_eq!(shown(&[], 0, Some(older), false), older);
        assert_eq!(shown(&[], 0, Some(blocks.len()), false), newest);
        // What was asked for stays when the text is written anew, and a click adds the page before.
        assert_eq!(shown(&blocks, older, None, false), older);
        assert_eq!(shown(&blocks, newest, None, true), older);
        assert_eq!(shown(&blocks, 0, None, true), 0);
        // A compaction changes the marks of old blocks, not which ones they are.
        let mut compacted = blocks.clone();
        compacted[older].mark = Some(9);
        assert_eq!(
            first_shown(&compacted, &blocks, older, None, false, LOOK, &words()),
            older
        );
        // Another branch from a point before the first block shown: the newest page again.
        let mut branch = blocks.clone();
        branch[newest] = block(Kind::Question, "Elsewhere", 0);
        assert_eq!(shown(&branch, newest, None, false), newest);
    }

    #[test]
    fn the_top_line_counts_the_older_questions() {
        let blocks = long(3);
        let text = plain(&page(&blocks, 4, LOOK, &words()));
        assert!(text.starts_with("↑ "), "{text}");
        assert!(text.lines().next().unwrap().contains('2'), "{text}");
        let raw = String::from_utf8(page(&blocks, 4, LOOK, &words())).unwrap();
        assert!(raw.contains("]8;;dogr-turn:earlier\x1b"));
        // With nothing older there is no such line.
        assert_eq!(
            page(&blocks, 0, LOOK, &words()),
            layout(&blocks, 0, LOOK, &words())
        );
    }

    #[test]
    fn the_panels_terminal_keeps_a_long_text() {
        let mut vt = Vt::new(START.0, START.1);
        vt.set_scrollback(KEPT_ROWS, KEPT_BYTES);
        vt.resize(80, 40, 8, 16);
        for row in 0..30_000 {
            vt.write(format!("row {row} {}\r\n", "x".repeat(60)).as_bytes());
        }
        assert!(vt.scrollbar().total >= 30_000);
    }
}
