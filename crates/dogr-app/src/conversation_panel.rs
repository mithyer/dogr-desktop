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
//! Every question and answer has a head line that can be clicked: the window then moves the agent's own screen there
//! (`turn_jump.rs`). Where the panel sits and what the window does with it is in
//! `ui/conversation_area.rs`. See `docs/design.md`, "Conversation panel".
// TEST:conversation_panel::tests (the plain parts); the panel is checked in a real window (docs/design.md, "Conversation panel")
use crate::conversation::{self, Block, Kind, Listed, Reader};
use crate::i18n::{t, tf};
use crate::palette::Palette;
use crate::session_ask::{Follower, Step, Told};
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
}

/// What the panel shows.
enum Stage {
    /// The sessions of the folder are being read.
    Looking,
    /// The sessions to choose from; empty when the folder has none yet.
    Choose(Vec<Listed>),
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
    /// The terminal its text is drawn in.
    screen: Screen,
    /// The session's name or first question; empty until it is known.
    title: String,
    /// What the last look at the file gave.
    state: FileState,
}

/// The terminal of the panel. It is kept when the panel goes along to another session, so the keyboard stays where it is.
struct Screen {
    /// The terminal.
    view: Entity<TerminalView>,
    /// Its number of columns, after every new size.
    sizes: async_channel::Receiver<usize>,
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
    sizes: async_channel::Sender<usize>,
}

impl TerminalIo for NoProgram {
    fn input(&self, _bytes: &[u8]) {}
    fn automatic_input(&self, _bytes: &[u8]) {}
    fn credit(&self, _n: usize) {}
    fn resize(&self, cols: u16, _rows: u16) {
        // The receiver is gone only when the panel is closing.
        let _ = self.sizes.try_send(usize::from(cols));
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
}

impl Words {
    /// The texts in the language of the moment.
    fn now() -> Words {
        Words {
            question: t("desktop.conversation.question").to_string(),
            answer: t("desktop.conversation.answer").to_string(),
            stopped: t("chat.stopped").to_string(),
            picture: format!("[{}]", t("chat.image")),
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
    let Look { width, ground } = look;
    let mut bytes = Vec::new();
    for (at, block) in blocks.iter().enumerate().skip(from) {
        let link = format!("{TURN_LINK}{at}");
        // The note that an answer was stopped stands below the text of that answer, under one head line.
        let goes_on = at > 0
            && block.kind != Kind::Question
            && blocks[at - 1].kind != Kind::Question
            && blocks[at - 1].entry == block.entry;
        if block.kind == Kind::Question {
            bytes.extend(turn_text::head(&words.question, &link, Some(ground)));
        } else if !goes_on {
            bytes.extend(turn_text::head(&words.answer, &link, None));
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
    /// The person's home folder, where the agent keeps its sessions.
    home: PathBuf,
    /// The pane's working folder.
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
    /// - `home`: the person's home folder.
    /// - `folder`: the pane's working folder, absolute.
    /// - `start`: where the pane's last panel was scrolled to (see [`Self::place`]); it counts only for the same session.
    /// - `source`: the pane's backend, when it can tell the session (see [`Self::set_source`]).
    /// - `palette`, `theme`: the window's and the terminal's colours.
    /// - `font_size`: the terminal text size in points.
    /// - `cx`: the panel's context.
    #[allow(clippy::too_many_arguments)] // Every one is a plain fact of the window; a struct would only rename them.
    pub fn new(
        address: String,
        home: PathBuf,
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
            home,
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
        if follow.state != FileState::Filled || follow.drawn.is_empty() {
            return None;
        }
        let vt = &follow.screen.view.read(cx).vt;
        let bar = vt.scrollbar();
        place_of(bar.total, bar.offset, bar.len).map(|part| Place {
            path: follow.path.clone(),
            cols: usize::from(vt.cols),
            row: bar.offset as usize,
            part,
        })
    }

    /// Takes a click on a head line: the window is asked to move the agent's screen there.
    ///
    /// # Parameters
    /// - `address`: the head line's address.
    /// - `cx`: the panel's context.
    fn clicked(&self, address: &str, cx: &mut Context<Self>) {
        let at = address
            .strip_prefix(TURN_LINK)
            .and_then(|at| at.parse().ok());
        if let (Stage::Follow(follow), Some(at)) = (&self.stage, at) {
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
                let Ok((home, folder)) =
                    this.read_with(cx, |panel, _| (panel.home.clone(), panel.folder.clone()))
                else {
                    return;
                };
                let mut found = cx
                    .background_executor()
                    .spawn(async move { conversation::sessions(&home, &folder) })
                    .await;
                let shown = this.update(cx, |panel, cx| {
                    if open_single && found.len() == 1 {
                        let only = found.remove(0);
                        // This replaces the task that is running here: it ends at its next wait.
                        panel.follow(only.path, only.title, cx);
                        return;
                    }
                    panel.stage = Stage::Choose(found);
                    cx.notify();
                });
                if shown.is_err() {
                    return;
                }
                cx.background_executor().timer(LIST_POLL).await;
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
        let sizes = screen.sizes.clone();
        self._task = Some(Self::read_on(path.clone(), sizes, width, start, cx));
        self.stage = Stage::Follow(Follow {
            path,
            drawn: Arc::default(),
            screen,
            title,
            state: FileState::Loading,
        });
        cx.notify();
    }

    /// Makes the panel's terminal, which no program is behind.
    ///
    /// # Parameters
    /// - `cx`: the panel's context.
    fn new_screen(&self, cx: &mut Context<Self>) -> Screen {
        let (tell, sizes) = async_channel::unbounded();
        let font = GridFont {
            family: fonts::FAMILY,
            size: self.font_size,
        };
        let theme = self.theme.clone();
        let folder = self.folder.clone();
        let view = cx.new(|cx| {
            let io: Rc<dyn TerminalIo> = Rc::new(NoProgram { sizes: tell });
            let mut view = TerminalView::new(Vt::new(START.0, START.1), io, font, PADDING, cx);
            view.set_theme(theme, cx);
            // A path in an answer opens like one in the pane itself.
            view.set_link_context(Some(folder), false);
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
            sizes,
            _copied: copied,
            _clicked: clicked,
        }
    }

    /// Reads a session file for as long as it is on show, and keeps the terminal's text in step with the file and with
    /// the terminal's width. One task does both, so a layout for an old width can never land after a newer one.
    ///
    /// # Parameters
    /// - `path`: the session file.
    /// - `sizes`: the terminal's number of columns, after every change.
    /// - `width`: its number of columns now, 0 when it was not drawn yet.
    /// - `start`: where to scroll to once the text is there; `None` for the newest rows.
    /// - `cx`: the panel's context.
    fn read_on(
        path: PathBuf,
        sizes: async_channel::Receiver<usize>,
        mut width: usize,
        start: Option<Place>,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        cx.spawn(async move |this, cx| {
            let mut reader = Reader::new(path);
            // The conversation as the file has it, and as it is on the screen (with the look it was laid out for).
            let mut blocks: Arc<Vec<Block>> = Arc::default();
            let mut drawn: Arc<Vec<Block>> = Arc::default();
            let mut drawn_look: Option<Look> = None;
            loop {
                let (back, read) = cx
                    .background_executor()
                    .spawn(async move {
                        let read = reader.poll();
                        let news = matches!(read, Ok(true)).then(|| reader.blocks());
                        (reader, read.map(|_| news))
                    })
                    .await;
                reader = back;
                let state = match read {
                    Err(_) => FileState::Unreadable,
                    Ok(news) => {
                        if let Some(news) = news {
                            blocks = Arc::new(news);
                        }
                        if blocks.is_empty() {
                            FileState::Empty
                        } else {
                            FileState::Filled
                        }
                    }
                };
                let first = blocks.first().map(|block| Arc::clone(&block.text));
                let Ok(ground) = this.update(cx, |panel, cx| {
                    panel.took(state, first.as_deref(), cx);
                    ground_of(&panel.theme)
                }) else {
                    return;
                };
                let look = Look { width, ground };
                if width > 0 && (drawn_look != Some(look) || blocks != drawn) {
                    // The text goes on below what is there; everything is written anew for another width or theme, or
                    // when the session went back to an earlier point.
                    let anew = drawn_look != Some(look) || !blocks.starts_with(&drawn);
                    let from = if anew { 0 } else { drawn.len() };
                    let (part, words) = (Arc::clone(&blocks), Words::now());
                    let bytes = cx
                        .background_executor()
                        .spawn(async move { layout(&part, from, look, &words) })
                        .await;
                    let Ok(place) = this.update(cx, |panel, cx| {
                        if let Stage::Follow(follow) = &mut panel.stage {
                            follow.drawn = Arc::clone(&blocks);
                        }
                        panel.write(&bytes, anew, cx)
                    }) else {
                        return;
                    };
                    let target = if drawn_look.is_some() {
                        place.map(Target::Part)
                    } else {
                        // The first text: where the last panel was left. The place in the text of another session means
                        // nothing in this one: start at the newest rows.
                        let left = start.as_ref().map(|start| start.target(width));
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
                match sizes
                    .recv()
                    .with_timeout(POLL, cx.background_executor())
                    .await
                {
                    Ok(Ok(cols)) => {
                        width = cols;
                        while let Ok(cols) = sizes.try_recv() {
                            width = cols;
                        }
                        if drawn_look.is_some_and(|look| look.width == width) {
                            // Only the height changed: a word from the "program" ends the terminal's wait for a redraw.
                            let _ = this.update(cx, |panel, cx| panel.write(&[], false, cx));
                        }
                    }
                    // The terminal is gone, and the panel's stage with it.
                    Ok(Err(_)) => return,
                    Err(_) => {}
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
    use super::{CLEAR, Look, Place, START, Target, Words, ground_of, layout, place_of, row_at};
    use crate::conversation::{Block, Kind};
    use dogr_term::vt::{Rgb, Theme, Vt};
    use std::path::PathBuf;
    use std::sync::Arc;

    /// A width of 40 cells and some ground.
    const LOOK: Look = Look {
        width: 40,
        ground: (1, 2, 3),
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
}
