//! The search panel: one box at the top middle of the window with a text field, a list or a count under it, and pages.
//!
//! The pages are switched with Tab and Shift+Tab (or a click on their name):
//!
//! - "Go to" lists the machines, workspaces, worktrees, named tabs, agents and panes together and puts the closest
//!   match first ([`crate::goto`] decides what is listed and in which order; this module draws it and does the jump).
//! - "Commands" lists what can be done from the keyboard: the buttons of the chosen pane, the text size, the side
//!   columns, the settings (the table and the order are in [`crate::commands`]; `ui/commands_area.rs` draws the list and
//!   runs the command).
//! - "Find" searches the screen and the history of the terminal that has the keyboard (the search runs in the terminal
//!   view; `ui/find_area.rs` owns what the page shows of it).
//!
//! Keys, while the panel is open: Up and Down move the cursor (on the find page: to the older or newer match), Enter
//! goes to the thing under the cursor or runs the command (on the find page: to the next older match), Esc closes the
//! panel and gives the keyboard back to the terminal. The mouse works too: a click on a row goes there, a click outside the panel closes it.
use super::*;
use crate::commands;
use crate::goto::{self, Entry, Hit, Kind, Place};
use dogr_term::vt::SearchLine;

actions!(
    search,
    [
        /// Opens the "Go to" page of the search panel.
        OpenGoto,
        /// Opens the "Commands" page of the search panel.
        OpenCommands,
        /// Opens the "Find" page of the search panel, on the terminal that has the keyboard.
        OpenFind,
        /// Closes the search panel.
        CloseSearch,
        /// Moves the cursor of the list one row up.
        SearchUp,
        /// Moves the cursor of the list one row down.
        SearchDown,
        /// Shows the next page of the panel.
        SearchNextPage,
        /// Shows the page before.
        SearchPreviousPage
    ]
);

/// Key context of the panel: its bindings only work while its text field has the keyboard.
const CONTEXT: &str = "SearchPanel";

/// The width of the panel at a UI scale of 100 %.
const PANEL_WIDTH: f32 = 620.0;

/// The gap between the top edge of the window and the panel at a UI scale of 100 %.
pub(super) const PANEL_TOP: f32 = 52.0;

/// How many rows of the list show at once.
pub(super) const VISIBLE_ROWS: usize = 8;

/// The height at a UI scale of 100 % of what the panel has besides the rows of the list (the row of pages, the field and
/// a margin below), so that a short window shows only the rows that fit under it.
const SEARCH_FRAME: f32 = 108.0;

/// The height of one row of the list at a UI scale of 100 %.
const ROW_HEIGHT: f32 = 46.0;

/// The side of the mark at the left of a row at a UI scale of 100 %.
const MARK_SIDE: f32 = 20.0;

/// A page of the search panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Page {
    /// Goes to a machine, workspace, tab, agent or pane.
    Goto,
    /// Runs a command: a button of the chosen pane, the text size, the side columns, the settings.
    Commands,
    /// Finds text in the terminal that has the keyboard.
    Find,
}

impl Page {
    /// The key of the text on the page's name chip.
    fn title_key(self) -> &'static str {
        match self {
            Page::Goto => "desktop.search.goto.title",
            Page::Commands => "desktop.search.commands.title",
            Page::Find => "desktop.search.find.title",
        }
    }

    /// The key of the text the empty field shows.
    fn placeholder_key(self) -> &'static str {
        match self {
            Page::Goto => "desktop.search.goto.placeholder",
            Page::Commands => "desktop.search.commands.placeholder",
            Page::Find => "desktop.find.placeholder",
        }
    }

    /// The keys that open the page, as a hover hint names them (the same keys [`bind_keys`] binds).
    ///
    /// # Parameters
    /// - `mac`: whether the system is macOS (Cmd) or another one (Ctrl+Shift, because plain Ctrl+P and Ctrl+F belong to
    ///   the programs in the terminals).
    ///
    /// # Returns
    /// The keys, such as `Cmd+P`.
    // TEST:search_area::tests[the_hints_name_the_keys_that_are_bound]
    pub(super) fn shortcut(self, mac: bool) -> &'static str {
        match (self, mac) {
            (Page::Goto, true) => "Cmd+P",
            (Page::Goto, false) => "Ctrl+Shift+O",
            (Page::Commands, true) => "Cmd+Shift+P",
            (Page::Commands, false) => "Ctrl+Shift+P",
            (Page::Find, true) => "Cmd+F",
            (Page::Find, false) => "Ctrl+Shift+F",
        }
    }
}

/// Binds the keys of the panel. Called once at start.
///
/// The shortcuts that open a page are Cmd+P ("Go to"), Cmd+Shift+P (commands) and Cmd+F (find) on macOS. Elsewhere plain
/// Ctrl+P and Ctrl+F belong to the programs in the terminals (the shell's history, vim), so Ctrl+Shift+O, Ctrl+Shift+P
/// and Ctrl+Shift+F are used there.
///
/// # Parameters
/// - `cx`: the application.
pub(super) fn bind_keys(cx: &mut App) {
    let (goto, commands, find) = if cfg!(target_os = "macos") {
        ("cmd-p", "cmd-shift-p", "cmd-f")
    } else {
        ("ctrl-shift-o", "ctrl-shift-p", "ctrl-shift-f")
    };
    cx.bind_keys([
        KeyBinding::new(goto, OpenGoto, None),
        KeyBinding::new(commands, OpenCommands, None),
        KeyBinding::new(find, OpenFind, None),
        KeyBinding::new("escape", CloseSearch, Some(CONTEXT)),
        KeyBinding::new("up", SearchUp, Some(CONTEXT)),
        KeyBinding::new("down", SearchDown, Some(CONTEXT)),
        KeyBinding::new("tab", SearchNextPage, Some(CONTEXT)),
        KeyBinding::new("shift-tab", SearchPreviousPage, Some(CONTEXT)),
    ]);
}

/// The open search panel.
pub(super) struct SearchPanel {
    /// The page that shows.
    pub(super) page: Page,
    /// The text field the person types in (one field for every page; each page puts its own words into it).
    pub(super) input: Entity<InputState>,
    /// The words typed on the "Go to" page, kept while another page shows.
    goto_text: String,
    /// The words typed on the "Commands" page, kept while another page shows.
    commands_text: String,
    /// The commands the commands page lists, as they were when the page was shown.
    pub(super) commands: Vec<commands::Row>,
    /// The name of each command in the person's language, in the order of `commands`.
    pub(super) command_titles: Vec<String>,
    /// The commands that match the words now, best first.
    pub(super) command_hits: Vec<commands::Hit>,
    /// The pane that had the keyboard when the commands list was made: the pane commands act on it, and a row made for
    /// another pane is not run (see [`commands::still_works`]).
    pub(super) command_pane: Option<String>,
    /// The pane that the find page searches (set while it shows).
    pub(super) find_pane: Option<String>,
    /// The matches the find page lists now, newest first (see [`crate::find::window`]).
    pub(super) find_lines: Vec<SearchLine>,
    /// Where the find page's list is scrolled to (it follows the selected match until the wheel or the bar moves it).
    pub(super) find_scroll: crate::find::ListScroll,
    /// What the terminal was last asked to search (`None` while no search is on). The words in the field that differ from
    /// it have not been searched yet (see [`crate::find::hold`]).
    pub(super) find_sent: Option<crate::find::Sent>,
    /// The wait before plain words are searched ([`crate::find::TYPING_REST`]); a new key replaces it, which drops (and so
    /// cancels) the one before, and it ends with the panel.
    pub(super) find_rest: Option<Task<()>>,
    /// Everything that can be gone to, as it was when the panel opened.
    entries: Vec<Entry>,
    /// The words that name each kind of thing in the person's language (typed in front, they put that kind first).
    kind_words: Vec<(Kind, String)>,
    /// What matches the text now, best first.
    hits: Vec<Hit>,
    /// The row the cursor is on (an index into the hits of the page that shows).
    pub(super) cursor: usize,
    /// The first row that shows (an index into the hits of the page that shows).
    pub(super) top: usize,
    /// Listens to the text field (a change, Enter); ends with the panel.
    _events: Subscription,
}

impl DogrApp {
    /// What the "Go to" page lists: every connected machine with the cards of its workspace column, then the quick
    /// commands of the terminal bar that can start now.
    ///
    /// # Returns
    /// The things, in the order of [`goto::entries`] and then [`goto::quick_entries`].
    // TEST:goto::tests[the_list_holds_every_thing_with_its_place, a_quick_command_is_listed_by_its_name_and_its_command_line]
    fn goto_entries(&self) -> Vec<Entry> {
        let machines: Vec<goto::Machine> = self
            .model
            .world
            .machines
            .iter()
            .filter(|machine| machine.connected())
            .map(|machine| goto::Machine {
                key: machine_key(machine).to_owned(),
                title: self.machine_title(machine),
                cards: self.machine_cards(machine, false),
            })
            .collect();
        let mut list = goto::entries(&machines);
        // A quick command whose button would do nothing (no pane to start over) is not offered.
        let can_run = self.quick_can_start();
        let usable: Vec<(usize, &crate::quick::QuickCommand)> = self
            .settings
            .quick
            .iter()
            .enumerate()
            .filter(|(index, command)| self.quick_usable(*index, command, can_run))
            .collect();
        list.extend(goto::quick_entries(&usable));
        list
    }

    /// Opens the panel on a page: lists everything for "Go to" or starts the search for the find page, puts the keyboard
    /// in the text field, and closes any other pop window. With the panel already open it shows that page instead.
    ///
    /// # Parameters
    /// - `page`: the page to show.
    /// - `window`: the window (the field takes the keyboard).
    /// - `cx`: the view context.
    // TEST: none; checked in a real window (docs/design.md, "The search panel")
    pub(super) fn open_search(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        // A big picture on show keeps the keyboard, and so does the clipboard panel.
        if self.preview.is_some() || self.clip.is_some() {
            return;
        }
        // The find page needs a terminal to search.
        if page == Page::Find && self.find_target().is_none() {
            return;
        }
        // A hover hint of the button that was clicked would stay over the panel (the pointer is still on the button).
        self.clear_hover(cx);
        if self.search.is_some() {
            self.search_show(page, window, cx);
            return;
        }
        self.close_pop(cx);
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t(Page::Goto.placeholder_key())));
        let events =
            cx.subscribe_in(
                &input,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => this.search_changed(cx),
                    InputEvent::PressEnter { shift, .. } => this.search_enter(*shift, window, cx),
                    _ => {}
                },
            );
        let entries = self.goto_entries();
        let kind_words: Vec<(Kind, String)> = Kind::ALL
            .iter()
            .map(|kind| (*kind, t(kind.label_key()).to_lowercase()))
            .collect();
        let hits = goto::rank(&entries, "", &kind_words);
        self.search = Some(SearchPanel {
            page: Page::Goto,
            input,
            goto_text: String::new(),
            commands_text: String::new(),
            commands: Vec::new(),
            command_titles: Vec::new(),
            command_hits: Vec::new(),
            command_pane: None,
            find_pane: None,
            find_lines: Vec::new(),
            find_scroll: crate::find::ListScroll::default(),
            find_sent: None,
            find_rest: None,
            entries,
            kind_words,
            hits,
            cursor: 0,
            top: 0,
            _events: events,
        });
        // The terminal must not take the keyboard back in this frame.
        self.focus_pending = false;
        self.search_show(page, window, cx);
    }

    /// Shows a page of the open panel: remembers the words of the page that goes, changes the hint and the words of
    /// the field, gives the field the keyboard with its words selected (typing replaces them).
    ///
    /// # Parameters
    /// - `page`: the page to show.
    /// - `window`: the window.
    /// - `cx`: the view context.
    pub(super) fn search_show(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.search.as_ref() else {
            return;
        };
        let input = panel.input.clone();
        if panel.page != page {
            // The page that goes: the "Go to" and command words stay in the panel, the find words with their pane.
            match panel.page {
                Page::Goto => {
                    let words = input.read(cx).value().to_string();
                    if let Some(panel) = self.search.as_mut() {
                        panel.goto_text = words;
                    }
                }
                Page::Commands => {
                    let words = input.read(cx).value().to_string();
                    if let Some(panel) = self.search.as_mut() {
                        panel.commands_text = words;
                    }
                }
                Page::Find => self.find_leave(cx),
            }
            if let Some(panel) = self.search.as_mut() {
                panel.page = page;
            }
            input.update(cx, |state, cx| {
                state.set_placeholder(t(page.placeholder_key()), window, cx)
            });
            match page {
                Page::Goto => {
                    let words = self
                        .search
                        .as_ref()
                        .map(|panel| panel.goto_text.clone())
                        .unwrap_or_default();
                    input.update(cx, |state, cx| state.set_value(words, window, cx));
                    self.goto_refresh(cx);
                }
                Page::Commands => {
                    let words = self
                        .search
                        .as_ref()
                        .map(|panel| panel.commands_text.clone())
                        .unwrap_or_default();
                    input.update(cx, |state, cx| state.set_value(words, window, cx));
                    // The list is made again each time the page shows: the chosen pane may have changed.
                    self.commands_enter(cx);
                }
                Page::Find => self.find_enter(window, cx),
            }
        }
        let focus = input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        input.update(cx, |state, cx| state.select_all(window, cx));
        cx.notify();
    }

    /// The pages the panel offers now, in the order Tab goes through them.
    ///
    /// # Returns
    /// "Go to" and "Commands" always; "Find" while a terminal has the keyboard.
    fn search_pages(&self) -> Vec<Page> {
        let mut pages = vec![Page::Goto, Page::Commands];
        if self.find_target().is_some() {
            pages.push(Page::Find);
        }
        pages
    }

    /// Shows the next or the previous page (Tab, Shift+Tab), wrapping around.
    ///
    /// # Parameters
    /// - `delta`: `1` for the next page, `-1` for the one before.
    /// - `window`: the window.
    /// - `cx`: the view context.
    fn search_cycle(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = self.search.as_ref().map(|panel| panel.page) else {
            return;
        };
        let pages = self.search_pages();
        let at = pages.iter().position(|p| *p == page).unwrap_or(0) as isize;
        let next = pages[(at + delta).rem_euclid(pages.len() as isize) as usize];
        self.search_show(next, window, cx);
    }

    /// Enter in the field: goes to the thing under the cursor ("Go to"), runs the command under it, or on the find page
    /// searches the words that have not been searched yet (a regular expression waits for this) and otherwise goes to the
    /// next older match, with Shift to the next newer one.
    ///
    /// # Parameters
    /// - `shift`: whether Shift was held.
    /// - `window`: the window (some commands open a pop window).
    /// - `cx`: the view context.
    fn search_enter(&mut self, shift: bool, window: &mut Window, cx: &mut Context<Self>) {
        match self.search.as_ref().map(|panel| (panel.page, panel.cursor)) {
            Some((Page::Goto, cursor)) => self.search_choose(cursor, cx),
            Some((Page::Commands, cursor)) => self.run_command(cursor, window, cx),
            Some((Page::Find, _)) => self.find_enter_key(shift, cx),
            None => {}
        }
    }

    /// The text of the field changed: the page does its part ("Go to" ranks the things again, find searches again).
    ///
    /// # Parameters
    /// - `cx`: the view context.
    fn search_changed(&mut self, cx: &mut Context<Self>) {
        match self.search.as_ref().map(|panel| panel.page) {
            Some(Page::Goto) => self.goto_refresh(cx),
            Some(Page::Commands) => self.commands_refresh(cx),
            Some(Page::Find) => self.find_changed(cx),
            None => {}
        }
    }

    /// Ranks the things of the "Go to" page again for the words in the field and puts the cursor on the best one.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    fn goto_refresh(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = self.search.as_mut() else {
            return;
        };
        let text = panel.input.read(cx).value();
        panel.hits = goto::rank(&panel.entries, &text, &panel.kind_words);
        panel.cursor = 0;
        panel.top = 0;
        cx.notify();
    }

    /// How many rows of the list show now: the most that fit under the panel's top edge in this window, up to
    /// [`VISIBLE_ROWS`]. The drawing, the cursor and the wheel all use this one number, so the row that the cursor is on
    /// is always on show.
    ///
    /// # Returns
    /// The number of rows (at least one).
    // TEST:goto::tests[a_short_window_shows_fewer_rows]
    pub(super) fn visible_rows(&self) -> usize {
        let row = match self.search.as_ref().map(|panel| panel.page) {
            Some(Page::Commands) => super::commands_area::COMMAND_ROW_HEIGHT,
            _ => ROW_HEIGHT,
        };
        let room = f32::from(self.viewport.height) - f32::from(self.ui(PANEL_TOP + SEARCH_FRAME));
        goto::rows_that_fit(room, f32::from(self.ui(row)), VISIBLE_ROWS)
    }

    /// Moves the cursor, wrapping around at both ends, and scrolls the list so that the cursor shows. On the find page
    /// it goes to the next older match (up) or the next newer one (down) instead.
    ///
    /// # Parameters
    /// - `delta`: `-1` for one row up, `1` for one row down.
    /// - `cx`: the view context.
    fn search_move(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self
            .search
            .as_ref()
            .is_some_and(|panel| panel.page == Page::Find)
        {
            self.find_step(delta > 0, cx);
            return;
        }
        let visible = self.visible_rows();
        let Some(panel) = self.search.as_mut() else {
            return;
        };
        let count = match panel.page {
            Page::Commands => panel.command_hits.len(),
            _ => panel.hits.len(),
        };
        if count == 0 {
            return;
        }
        panel.cursor = (panel.cursor as isize + delta).rem_euclid(count as isize) as usize;
        if panel.cursor < panel.top {
            panel.top = panel.cursor;
        } else if panel.cursor >= panel.top + visible {
            panel.top = panel.cursor + 1 - visible;
        }
        cx.notify();
    }

    /// Scrolls the list with the mouse wheel, without moving the cursor.
    ///
    /// # Parameters
    /// - `rows`: how many rows to move the first visible row (negative: up).
    /// - `cx`: the view context.
    fn search_scroll(&mut self, rows: isize, cx: &mut Context<Self>) {
        let visible = self.visible_rows();
        let Some(panel) = self.search.as_mut() else {
            return;
        };
        let count = match panel.page {
            Page::Commands => panel.command_hits.len(),
            _ => panel.hits.len(),
        };
        let last = count.saturating_sub(visible);
        panel.top = (panel.top as isize + rows).clamp(0, last as isize) as usize;
        cx.notify();
    }

    /// Closes the panel and gives the keyboard back to the terminal.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    pub(super) fn close_search(&mut self, cx: &mut Context<Self>) {
        // The find page ends its search and keeps its words for the pane.
        if self
            .search
            .as_ref()
            .is_some_and(|panel| panel.page == Page::Find)
        {
            self.find_leave(cx);
        }
        if self.search.take().is_some() {
            self.focus_pending = true;
            cx.notify();
        }
    }

    /// Goes to the thing on a row of the list and closes the panel. A thing that is gone since the list was made (its
    /// machine, workspace or pane closed) is not gone to: the panel stays open and lists what there is now.
    ///
    /// # Parameters
    /// - `at`: the row (an index into the hits).
    /// - `cx`: the view context.
    // TEST:goto::tests[a_place_is_found_while_its_parts_are_still_there]
    fn search_choose(&mut self, at: usize, cx: &mut Context<Self>) {
        let chosen = self
            .search
            .as_ref()
            .and_then(|panel| panel.hits.get(at))
            .and_then(|hit| self.search.as_ref()?.entries.get(hit.index))
            .map(|entry| (entry.kind, entry.place.clone(), entry.quick));
        let Some((kind, place, quick)) = chosen else {
            return;
        };
        match quick {
            // A quick command starts as its button does, over the pane that is shown.
            Some(index) => {
                self.search = None;
                self.quick_open(index, cx);
            }
            None => {
                if self.go_to(kind, &place, cx) {
                    self.search = None;
                } else {
                    // The thing went while the panel was open: list again what there is now.
                    let entries = self.goto_entries();
                    if let Some(panel) = self.search.as_mut() {
                        panel.entries = entries;
                    }
                    self.goto_refresh(cx);
                }
            }
        }
    }

    /// Makes a place the chosen one: its machine, and its pane (or, without one, its workspace or the machine's first
    /// pane), and gives the keyboard to the terminal there. The place is looked at first, so nothing changes when it
    /// is gone: a machine, a pane or a workspace that closed while the list was open.
    ///
    /// # Parameters
    /// - `kind`: what the row was (a pane or an agent has to be that very pane; a workspace or a tab may fall back to
    ///   its workspace when only the pane it preferred is gone).
    /// - `place`: where to go.
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// `true` when the place was gone to; `false` when it is gone (nothing was changed).
    fn go_to(&mut self, kind: Kind, place: &Place, cx: &mut Context<Self>) -> bool {
        let Some(machine) = self.model.machine(&place.machine) else {
            return false;
        };
        // The panes are named by their keys, the spaces by the core's own ids.
        let pane_keys: Vec<String> = machine.panes().map(PaneView::key).collect();
        let panes: Vec<&str> = pane_keys.iter().map(String::as_str).collect();
        let spaces: Vec<&str> = machine
            .workspaces
            .iter()
            .map(WorkspaceView::space_id)
            .collect();
        let Some(target) = goto::resolve(kind, place, &spaces, &panes) else {
            return false;
        };
        self.model.reach_machine(&place.machine);
        match target {
            goto::Target::Pane(pane) => self.model.select_pane(&pane),
            goto::Target::Space(space) => self.model.select_space_in(&place.machine, &space),
            goto::Target::Machine => {
                self.model.select_machine(&place.machine);
                self.model.select_first_pane();
            }
        }
        // A hidden terminal lost the keyboard focus when it left the window; give it back.
        self.focus_pending = true;
        self.ensure_attached(cx);
        cx.notify();
        true
    }

    /// The search panel with the backdrop that closes it when pressed; `None` while it is closed. The "Go to" page dims
    /// the window behind it and keeps the mouse; the find page leaves the terminal as it is (the matches show through
    /// and a press or the wheel goes on to the terminal).
    ///
    /// # Parameters
    /// - `cx`: the view context.
    pub(super) fn search_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let panel = self.search.as_ref()?;
        let p = self.palette.clone();
        let finding = panel.page == Page::Find;
        let visible = self.visible_rows();
        // The names of the pages, the one that shows drawn as chosen; a click shows that page.
        let pages = h_flex()
            .gap_1()
            .px_2()
            .pt_2()
            .children(self.search_pages().into_iter().map(|page| {
                let chosen = page == panel.page;
                let chip = div()
                    .id(SharedString::from(format!("search-page-{page:?}")))
                    .px_2()
                    .py_0p5()
                    .rounded_md()
                    .text_xs()
                    .cursor_pointer()
                    .text_color(if chosen { p.foreground } else { p.muted })
                    .hover(|s| s.bg(p.hover))
                    .child(t(page.title_key()));
                let chip = if chosen { chip.bg(p.selected) } else { chip };
                chip.on_click(cx.listener(move |this, _, window, cx| {
                    this.search_show(page, window, cx);
                }))
            }));
        let mut field = h_flex()
            .gap_2()
            .items_center()
            .px_3()
            .py_1p5()
            .child(Icon::new(IconName::Search).size_4().text_color(p.muted))
            // The switch to a regular expression sits right after the magnifier, where it is seen (find page only, and only
            // where the pane's backend can search for one).
            .children(if finding { self.find_head(cx) } else { None })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&panel.input).appearance(false).bordered(false)),
            );
        let mut card =
            v_flex()
                .id("search-panel")
                .key_context(CONTEXT)
                .on_action(cx.listener(|this, _: &CloseSearch, _, cx| this.close_search(cx)))
                .on_action(cx.listener(|this, _: &SearchUp, _, cx| this.search_move(-1, cx)))
                .on_action(cx.listener(|this, _: &SearchDown, _, cx| this.search_move(1, cx)))
                .on_action(cx.listener(|this, _: &SearchNextPage, window, cx| {
                    this.search_cycle(1, window, cx)
                }))
                .on_action(cx.listener(|this, _: &SearchPreviousPage, window, cx| {
                    this.search_cycle(-1, window, cx)
                }))
                .w(self.ui(PANEL_WIDTH))
                .max_w(relative(0.92))
                .rounded_lg()
                .border_1()
                .border_color(p.border)
                .bg(p.popover)
                .shadow_lg()
                .overflow_hidden()
                // A press inside the panel must not reach the backdrop (which closes it).
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(pages);
        if finding {
            // The count of matches and the buttons, and the lines of the matches. The card takes the pointer from the
            // terminal below it, so that the wheel over the panel scrolls the list and never the terminal.
            field = field.child(self.find_tail(cx));
            card = card
                .occlude()
                .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                    this.find_wheel(event, cx);
                }))
                .child(field);
            if !panel.find_lines.is_empty() {
                card = card.child(self.find_list(cx));
            }
        } else {
            let list = if panel.page == Page::Commands {
                self.commands_list(cx)
            } else {
                let rows: Vec<AnyElement> = panel
                    .hits
                    .iter()
                    .enumerate()
                    .skip(panel.top)
                    .take(visible)
                    .filter_map(|(at, hit)| {
                        let entry = panel.entries.get(hit.index)?;
                        Some(self.search_row(entry, hit, at, at == panel.cursor, cx))
                    })
                    .collect();
                if panel.hits.is_empty() {
                    div()
                        .p_4()
                        .text_color(p.muted)
                        .child(t("desktop.search.none"))
                        .into_any_element()
                } else {
                    v_flex().children(rows).into_any_element()
                }
            };
            card = card
                .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                    let dy = f32::from(event.delta.pixel_delta(px(16.0)).y);
                    if dy > 0.0 {
                        this.search_scroll(-1, cx);
                    } else if dy < 0.0 {
                        this.search_scroll(1, cx);
                    }
                }))
                .child(field.border_b_1().border_color(p.border))
                .child(list);
        }
        let backdrop = div()
            .id("search-backdrop")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .justify_center()
            .items_start()
            .pt(self.ui(PANEL_TOP))
            // A press outside closes the panel (on the find page it also goes on to the terminal below).
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, _, cx| this.close_search(cx)),
            );
        let backdrop = if finding {
            backdrop
        } else {
            backdrop.bg(p.canvas.opacity(0.45)).occlude()
        };
        Some(backdrop.child(card).into_any_element())
    }

    /// One row of the list: the mark, the name (with the letters that matched in the accent colour), the line that says
    /// where the thing is, and at the right the dot and age of an agent, the reason of the match when it is not the name,
    /// and the kind.
    ///
    /// # Parameters
    /// - `entry`: the thing.
    /// - `hit`: how it matched.
    /// - `at`: the row's place in the list (what a click goes to).
    /// - `selected`: whether the cursor is on it.
    /// - `cx`: the view context.
    fn search_row(
        &self,
        entry: &Entry,
        hit: &Hit,
        at: usize,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = &self.palette;
        let side = self.scaled(MARK_SIDE);
        let mark: AnyElement = match (entry.kind, entry.program) {
            (Kind::Agent | Kind::Pane, Some(program)) => {
                program_icon(program, self.ui(f32::from(ROW_SIDE)), p.foreground)
            }
            (Kind::Quick, _) => match entry.quick.and_then(|i| self.settings.quick.get(i)) {
                Some(command) => {
                    self.quick_picture(command, self.ui(f32::from(ROW_SIDE)), p.foreground)
                }
                None => div().size(px(side)).into_any_element(),
            },
            (Kind::Machine, _) => match self.model.machine(&entry.place.machine) {
                Some(machine) => self.machine_badge(machine, side).into_any_element(),
                None => div().size(px(side)).into_any_element(),
            },
            _ => self
                .avatar(entry.slot, &entry.initial, side)
                .into_any_element(),
        };
        // The letters of the name that matched, in the accent colour and bold.
        let letters: Vec<(usize, char)> = entry.name.char_indices().collect();
        let mut marked: Vec<(std::ops::Range<usize>, HighlightStyle)> = Vec::new();
        for &place in &hit.marks {
            if let Some(&(start, letter)) = letters.get(place) {
                marked.push((
                    start..start + letter.len_utf8(),
                    HighlightStyle {
                        color: Some(p.accent),
                        font_weight: Some(FontWeight::BOLD),
                        ..Default::default()
                    },
                ));
            }
        }
        let name = StyledText::new(entry.name.clone()).with_highlights(marked);
        let dot = entry.status.map(|(status, failed)| {
            let colour = if failed {
                p.blocked
            } else {
                self.status_colour(status)
            };
            // Keyed by the pane, as the card's own row is, so that both show the same fade.
            let key = entry
                .place
                .pane
                .clone()
                .unwrap_or_else(|| entry.key.clone());
            div()
                .flex_none()
                .child(crate::status_dot::status_dot_fading(
                    &key,
                    colour,
                    crate::status_dot::DotLook::of_status(status, failed),
                ))
        });
        let reason = hit
            .tag
            .and_then(|field| field.tag_key())
            .map(|key| div().flex_none().text_xs().text_color(p.dim).child(t(key)));
        let id = SharedString::from(format!("search-row-{}", entry.key));
        let row = h_flex()
            .id(id)
            .h(self.ui(ROW_HEIGHT))
            .px_3()
            .gap_2()
            .items_center()
            .cursor_pointer();
        // The row under the cursor is drawn as chosen.
        let row = if selected { row.bg(p.selected) } else { row };
        row.hover(|row| row.bg(p.hover))
            .on_click(cx.listener(move |this, _, _, cx| this.search_choose(at, cx)))
            .child(
                div()
                    .flex_none()
                    .w(px(side))
                    .flex()
                    .justify_center()
                    .child(mark),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(name))
                    .child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(p.muted)
                            .child(entry.context.clone()),
                    ),
            )
            .children(reason)
            .children(
                entry
                    .age
                    .clone()
                    .map(|age| div().flex_none().text_xs().text_color(p.dim).child(age)),
            )
            .children(dot)
            .child(
                div()
                    .flex_none()
                    .px_1p5()
                    .rounded_sm()
                    .border_1()
                    .border_color(p.border)
                    .text_xs()
                    .text_color(p.muted)
                    .child(t(entry.kind.label_key())),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    // Named, not `super::*`: the glob would bring in the toolkit's own `test` macro in place of the standard one.
    use super::Page;

    /// The name chip and the empty field of every page have a text in all twelve languages. The keys are chosen by a
    /// `match`, so the scan of the literal calls in `i18n::tests` does not see them.
    // TEST:i18n::tests[every_key_in_the_code_has_twelve_texts]
    #[test]
    fn every_page_has_twelve_texts() {
        for page in [Page::Goto, Page::Commands, Page::Find] {
            crate::i18n::twelve_texts(page.title_key()).unwrap();
            crate::i18n::twelve_texts(page.placeholder_key()).unwrap();
        }
        // The line shown for a list with nothing in it.
        crate::i18n::twelve_texts("desktop.search.none").unwrap();
    }

    /// The keys a hover hint names are the keys that are bound, and the find page's keys are the ones the commands
    /// page shows for "Find in terminal".
    // TEST:commands[shortcuts_follow_the_system]
    #[test]
    fn the_hints_name_the_keys_that_are_bound() {
        assert_eq!(Page::Goto.shortcut(true), "Cmd+P");
        assert_eq!(Page::Goto.shortcut(false), "Ctrl+Shift+O");
        assert_eq!(Page::Commands.shortcut(true), "Cmd+Shift+P");
        assert_eq!(Page::Commands.shortcut(false), "Ctrl+Shift+P");
        for mac in [true, false] {
            assert_eq!(
                Some(Page::Find.shortcut(mac).to_owned()),
                crate::commands::shortcut(crate::commands::Command::Find, mac)
            );
        }
    }
}
