//! Find in a terminal: the "Find" page of the search panel (Cmd+F, or Ctrl+Shift+F off macOS).
//!
//! The search itself runs in the terminal view (`dogr_term::view::TerminalView::find_set` and the others, on
//! libghostty's search, which also paints the matches); the page owns what the person sees of it: the text that was
//! typed (kept per pane), whether it is read as a regular expression (kept per pane too), the line that counts the
//! matches, the buttons that step through them and the keys. What a state of the search says is decided by
//! [`crate::find`]. The panel itself (the field, the pages, the backdrop) is in `ui/search_area.rs`.
//!
//! Behaviour, as in herdr-app: Enter (and the Up key) goes to the next match up (older), Shift+Enter (and the Down key)
//! to the one down (newer), Esc closes the panel, ends the search and gives the keyboard back to the program. A pane
//! remembers what was typed while the page is closed, and the text is searched again when the page is opened again.
//!
//! Under the field the page lists the matches with the line of the terminal each is on (up to twenty rows, fewer in a
//! short window), the selected one in the middle (older ones above, as in the terminal); a click on a line goes to that
//! match. The wheel over the panel scrolls the list (never the terminal under it), and so does a bar at the list's right
//! edge, which can be dragged or clicked. While a full-screen program has the alternate screen, a line under the field says
//! that only the screen on show is searched.
use super::terminal_area::NoGhost;
use super::*;
use crate::find::{self, FindLabel, Matcher};
use dogr_term::vt::SearchLine;

/// The side of a button of the page at a UI scale of 100 %.
const BUTTON_SIDE: f32 = 22.0;

/// The height (and least width) of the switch to a regular expression at a UI scale of 100 %: bigger than the small
/// buttons at the right, because it sits next to the magnifier and has to be seen.
const SWITCH_SIDE: f32 = 26.0;

/// The height of a row of the list of matches at a UI scale of 100 %.
const LINE_HEIGHT: f32 = 28.0;

/// The height of what the panel has besides the rows of the list at a UI scale of 100 %: the row of pages, the field,
/// the list's padding and a margin (a little more than drawn, so the match is never close to the edge).
const FIND_FRAME: f32 = 96.0;

/// The height of the line that says only the screen on show is searched, at a UI scale of 100 %.
const NOTE_HEIGHT: f32 = 22.0;

/// The width of the list's scroll bar at a UI scale of 100 %.
const BAR_WIDTH: f32 = 6.0;

/// The gap between the scroll bar and the right edge of the panel at a UI scale of 100 %.
const BAR_GAP: f32 = 2.0;

/// The key under which the list's bounds are kept ([`DogrApp::track`]); the scroll bar reads the pointer's place
/// along it.
const LIST_KEY: &str = "find-rows";

/// The payload of a drag that carries the list's scroll bar.
pub(super) struct FindScrollDrag;

impl DogrApp {
    /// Notes that a terminal asked for the find page (the person pressed the shortcut in it). The page opens at the
    /// next frame, when a window is at hand to give the keyboard to the field.
    ///
    /// # Parameters
    /// - `address`: the pane that asked (only used to ask for a frame).
    /// - `cx`: the view context.
    // TEST: none; checked in a real window (docs/design.md, "Find in the terminal")
    pub(super) fn ask_find(&mut self, address: &str, cx: &mut Context<Self>) {
        self.find_pending = Some(address.to_owned());
        cx.notify();
    }

    /// Opens the find page that was asked for, if any. Called at the start of a frame.
    ///
    /// # Parameters
    /// - `window`: the window (the field takes the keyboard).
    /// - `cx`: the view context.
    pub(super) fn open_pending_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find_pending.take().is_some() {
            self.open_search(search_area::Page::Find, window, cx);
        }
    }

    /// The pane that the find page would search: the one that has the keyboard (a floating window over the shown tab
    /// first, as for [`DogrApp::chosen_view`]), once its terminal is attached.
    ///
    /// # Returns
    /// The pane's address, or `None` when no terminal is chosen.
    pub(super) fn find_target(&self) -> Option<String> {
        let address = match self.float_here() {
            Some(float) if !float.address.is_empty() => float.address.clone(),
            _ => self.model.selection.pane.clone()?,
        };
        self.panes.contains_key(&address).then_some(address)
    }

    /// The terminal view of the pane that the find page searches.
    ///
    /// # Parameters
    /// - `cx`: the view context (to read the panel).
    ///
    /// # Returns
    /// The view, or `None` when the panel is not on the find page or the pane is gone.
    fn find_view(&self, cx: &App) -> Option<Entity<TerminalView>> {
        let _ = cx;
        let pane = self.search.as_ref()?.find_pane.as_ref()?;
        self.panes.get(pane).map(|pane| pane.view.clone())
    }

    /// Shows the find page: remembers the pane to search, puts the words that were typed for it into the field and
    /// searches for them. Called with the panel already on the find page.
    ///
    /// # Parameters
    /// - `window`: the window.
    /// - `cx`: the view context.
    pub(super) fn find_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pane) = self.find_target() else {
            return;
        };
        let words = self.find_words.get(&pane).cloned().unwrap_or_default();
        let regex = self.find_reads_patterns(&pane, cx);
        let Some(panel) = self.search.as_mut() else {
            return;
        };
        panel.find_pane = Some(pane.clone());
        panel.find_scroll.follow();
        // The words that are searched now are the ones in the field, read the way the pane has them (a later change of the
        // field is compared with them).
        panel.find_sent = (!words.is_empty()).then(|| find::Sent {
            words: words.clone(),
            regex,
        });
        let input = panel.input.clone();
        input.update(cx, |state, cx| state.set_value(words.clone(), window, cx));
        if !words.is_empty()
            && let Some(view) = self.find_view(cx)
        {
            view.update(cx, |view, cx| view.find_set(&words, regex, cx));
        }
        self.find_refresh(cx);
    }

    /// Whether the words of a pane are searched as a regular expression now: the person switched it on for the pane
    /// and the pane can be searched for one (a pane of another backend, or one attached anew to an older one, searches the
    /// words as they are, except on the alternate screen, which the window searches by itself).
    ///
    /// # Parameters
    /// - `pane`: the pane's address.
    /// - `cx`: the app context (to ask the terminal's view).
    ///
    /// # Returns
    /// `true` when the search reads the words as a pattern.
    // TEST:find::tests[a_snippet_marks_what_a_pattern_matches]
    pub(super) fn find_reads_patterns(&self, pane: &str, cx: &App) -> bool {
        self.find_regex.contains(pane)
            && self
                .panes
                .get(pane)
                .is_some_and(|pane| pane.view.read(cx).find_can_regex())
    }

    /// How many rows of the list fit in this window: the most that leaves the terminal below the panel a quarter of the
    /// window, up to [`find::LIST_ROWS`]. The drawing, the reading of the matches, the wheel and the bar all use this
    /// one number.
    ///
    /// # Returns
    /// The number of rows (at least one).
    // TEST:find::tests[a_short_window_shows_fewer_rows]
    pub(super) fn find_rows(&self) -> usize {
        find::rows_that_fit(
            f32::from(self.viewport.height),
            // Room for the note as well, whether it shows or not: the list must not change with the program.
            f32::from(self.ui(search_area::PANEL_TOP + FIND_FRAME + NOTE_HEIGHT)),
            f32::from(self.ui(LINE_HEIGHT)),
        )
    }

    /// Reads the matches the list shows now from the terminal's search. Called when the page opens, when the words
    /// change and whenever the search reports news (a match counted, another one selected).
    ///
    /// # Parameters
    /// - `cx`: the view context.
    // TEST:find::tests[the_list_shows_a_few_matches_around_the_selected_one, the_wheel_moves_the_list_by_rows_and_stops_at_its_ends]
    pub(super) fn find_refresh(&mut self, cx: &mut Context<Self>) {
        let rows = self.find_rows();
        let mut listed = 0;
        let lines = match (self.find_view(cx), self.search.as_ref()) {
            (Some(view), Some(panel)) if !panel.input.read(cx).value().is_empty() => {
                let view = view.read(cx);
                let progress = view.find_progress();
                // The rows the list will have once it is read: the cover below is for them.
                listed = progress.total.min(rows);
                let wanted = panel
                    .find_scroll
                    .window(progress.total, progress.selected, rows);
                view.find_lines(wanted.start, wanted.len())
            }
            _ => Vec::new(),
        };
        if let Some(panel) = self.search.as_mut() {
            panel.find_lines = lines;
        }
        self.find_cover(listed, cx);
    }

    /// Tells the searched terminal how far down the window the panel covers it, so that the match that is selected
    /// is kept below the panel. The panel's lower edge is worked out from the sizes it is drawn with: the top gap, the
    /// row of pages, the field and the rows the list has.
    ///
    /// # Parameters
    /// - `listed`: how many rows the list has (or will have, once the matches are read).
    /// - `cx`: the view context.
    fn find_cover(&self, listed: usize, cx: &mut Context<Self>) {
        let bottom = self.ui(search_area::PANEL_TOP + FIND_FRAME + LINE_HEIGHT * listed as f32);
        if let Some(view) = self.find_view(cx) {
            view.update(cx, |view, _| view.find_cover(bottom));
        }
    }

    /// Scrolls the list by what the wheel turned over the panel.
    ///
    /// # Parameters
    /// - `event`: the wheel event; a turn that shows older text (up) shows older matches.
    /// - `cx`: the view context.
    // TEST:find::tests[the_wheel_moves_the_list_by_rows_and_stops_at_its_ends]
    pub(super) fn find_wheel(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let line = self.ui(LINE_HEIGHT);
        let rows = self.find_rows();
        let delta = f32::from(event.delta.pixel_delta(line).y) / f32::from(line).max(1.0);
        let Some(progress) = self.find_view(cx).map(|view| view.read(cx).find_progress()) else {
            return;
        };
        let moved = self.search.as_mut().is_some_and(|panel| {
            panel
                .find_scroll
                .turn(delta, progress.total, progress.selected, rows)
        });
        if moved {
            self.find_refresh(cx);
            cx.notify();
        }
    }

    /// Puts the list where a pointer on the scroll bar says (a press on the bar, or a drag along it).
    ///
    /// # Parameters
    /// - `y`: the pointer's height in window pixels.
    /// - `cx`: the view context.
    // TEST:find::tests[the_thumb_follows_the_pointer_and_the_list_the_thumb]
    fn find_bar_at(&mut self, y: Pixels, cx: &mut Context<Self>) {
        let Some(bounds) = self.anchors.borrow().get(LIST_KEY).copied() else {
            return;
        };
        let height = f32::from(bounds.size.height);
        if height <= 0.0 {
            return;
        }
        let at = f32::from(y - bounds.origin.y) / height;
        let rows = self.find_rows();
        let Some(progress) = self.find_view(cx).map(|view| view.read(cx).find_progress()) else {
            return;
        };
        let moved = self.search.as_mut().is_some_and(|panel| {
            panel
                .find_scroll
                .drag(at, progress.total, rows, progress.selected)
        });
        if moved {
            self.find_refresh(cx);
            cx.notify();
        }
    }

    /// The search of a pane reported news: when the find page shows that pane, its mode is reconciled (for example
    /// after entering or leaving the alternate screen) and its list and count are read again.
    ///
    /// # Parameters
    /// - `address`: the pane whose search changed.
    /// - `cx`: the view context.
    // TEST:find::tests[mode_sync_reconciles_regex_availability_changes]
    pub(super) fn find_news(&mut self, address: &str, cx: &mut Context<Self>) {
        let showing = self.search.as_ref().is_some_and(|panel| {
            panel.page == search_area::Page::Find && panel.find_pane.as_deref() == Some(address)
        });
        if showing {
            let sync = self.search.as_ref().map(|panel| {
                let words = panel.input.read(cx).value();
                let regex = self.find_reads_patterns(address, cx);
                find::mode_sync(
                    panel.find_sent.as_ref(),
                    &words,
                    regex,
                    panel.find_rest.is_some(),
                )
            });
            match sync {
                Some(find::ModeSync::Downgraded { wait }) => {
                    if let Some(sent) = self
                        .search
                        .as_mut()
                        .and_then(|panel| panel.find_sent.as_mut())
                    {
                        sent.regex = false;
                    }
                    if wait {
                        self.find_wait(cx);
                    }
                }
                Some(find::ModeSync::WaitPlain) => self.find_wait(cx),
                Some(find::ModeSync::ClearForPattern) => {
                    self.find_clear(cx);
                    return;
                }
                Some(find::ModeSync::Keep) | None => {}
            }
            self.find_refresh(cx);
        }
        cx.notify();
    }

    /// Leaves the find page (another page shows, or the panel closes): remembers the words for the pane and ends its
    /// search, so that no matches stay painted on the screen.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    pub(super) fn find_leave(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = self.search.as_ref() else {
            return;
        };
        let Some(pane) = panel.find_pane.clone() else {
            return;
        };
        let words = panel.input.read(cx).value().to_string();
        if words.is_empty() {
            self.find_words.remove(&pane);
        } else {
            self.find_words.insert(pane, words);
        }
        // Nothing is searched any more, and a search that was still waiting for the typing rest never starts.
        if let Some(panel) = self.search.as_mut() {
            panel.find_rest = None;
            panel.find_sent = None;
        }
        if let Some(view) = self.find_view(cx) {
            // The panel no longer covers the screen.
            view.update(cx, |view, cx| {
                view.find_cover(px(0.));
                view.find_end(cx);
            });
        }
    }

    /// The words in the field changed (the person typed, or the switch to a regular expression was used). What happens
    /// depends on how the words are read ([`find::hold`]):
    ///
    /// - plain words are searched after the typing rest ([`find::TYPING_REST`], a new key starts the wait again);
    /// - a regular expression is not searched while it is typed: the matches of what was searched before go (they are of
    ///   another expression) and the page asks for Enter;
    /// - an empty field ends the search at once.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    // TEST:find::tests[a_pattern_waits_for_enter_and_plain_words_for_the_rest]; the wait and the keys are checked in a real window
    pub(super) fn find_changed(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = self.search.as_ref() else {
            return;
        };
        let words = panel.input.read(cx).value().to_string();
        let Some(pane) = panel.find_pane.clone() else {
            return;
        };
        let regex = self.find_reads_patterns(&pane, cx);
        let held = find::hold(panel.find_sent.as_ref(), &words, regex);
        let searched = panel.find_sent.is_some();
        self.find_words.insert(pane, words.clone());
        match held {
            find::Hold::Rest => self.find_wait(cx),
            find::Hold::Enter => {
                // The matches on show belong to the expression that was searched before: they go until Enter.
                if searched {
                    self.find_clear(cx);
                } else if let Some(panel) = self.search.as_mut() {
                    panel.find_rest = None;
                }
            }
            find::Hold::None => {
                // An empty field ends a search that is on; words that are the searched ones again cancel the wait.
                if words.is_empty() && searched {
                    self.find_search(cx);
                } else if let Some(panel) = self.search.as_mut() {
                    panel.find_rest = None;
                }
            }
        }
        cx.notify();
    }

    /// Starts the wait before plain words are searched; a wait that was still going is dropped, which cancels it.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    fn find_wait(&mut self, cx: &mut Context<Self>) {
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(find::TYPING_REST).await;
            // The page may be gone by now (then there is nothing to search).
            this.update(cx, |this, cx| this.find_run(cx)).ok();
        });
        if let Some(panel) = self.search.as_mut() {
            panel.find_rest = Some(task);
        }
    }

    /// Searches the words in the field now, whatever they wait for (Enter, the confirm button, a click on the switch, or
    /// the end of the wait): a wait that was still going is dropped. An empty field ends the search.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    pub(super) fn find_search(&mut self, cx: &mut Context<Self>) {
        if let Some(panel) = self.search.as_mut() {
            panel.find_rest = None;
        }
        self.find_run(cx);
    }

    /// The search itself: reads the field and the pane's way of reading it, tells the terminal, and keeps what was told so
    /// that later changes are compared with it. (The wait calls this directly, so that it does not drop its own task.)
    ///
    /// # Parameters
    /// - `cx`: the view context.
    fn find_run(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = self.search.as_ref() else {
            return;
        };
        let words = panel.input.read(cx).value().to_string();
        let regex = panel
            .find_pane
            .as_deref()
            .is_some_and(|pane| self.find_reads_patterns(pane, cx));
        if let Some(panel) = self.search.as_mut() {
            panel.find_sent = (!words.is_empty()).then(|| find::Sent {
                words: words.clone(),
                regex,
            });
            // A new search starts at the newest matches again.
            panel.find_scroll.follow();
        }
        if let Some(view) = self.find_view(cx) {
            view.update(cx, |view, cx| {
                if words.is_empty() {
                    view.find_end(cx);
                } else {
                    view.find_set(&words, regex, cx);
                }
            });
        }
        self.find_refresh(cx);
        cx.notify();
    }

    /// Ends the search that is on without touching the words in the field (a regular expression was changed, so the
    /// matches of the old one must not stay), and lists nothing until the new one is searched.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    fn find_clear(&mut self, cx: &mut Context<Self>) {
        if let Some(panel) = self.search.as_mut() {
            panel.find_rest = None;
            panel.find_sent = None;
            panel.find_scroll.follow();
        }
        if let Some(view) = self.find_view(cx) {
            view.update(cx, |view, cx| view.find_end(cx));
        }
        self.find_refresh(cx);
        cx.notify();
    }

    /// Enter in the field of the find page: searches the words that have not been searched yet (a regular expression waits
    /// for this, plain words may not have had their rest yet), and goes to another match when there is nothing new.
    ///
    /// # Parameters
    /// - `shift`: whether Shift was held (to the next newer match instead of the next older one).
    /// - `cx`: the view context.
    // TEST:find::tests[a_pattern_waits_for_enter_and_plain_words_for_the_rest]
    pub(super) fn find_enter_key(&mut self, shift: bool, cx: &mut Context<Self>) {
        let Some(panel) = self.search.as_ref() else {
            return;
        };
        let words = panel.input.read(cx).value().to_string();
        let regex = panel
            .find_pane
            .as_deref()
            .is_some_and(|pane| self.find_reads_patterns(pane, cx));
        if find::hold(panel.find_sent.as_ref(), &words, regex) == find::Hold::None {
            self.find_step(shift, cx);
        } else {
            self.find_search(cx);
        }
    }

    /// Goes to the match at a place of the list (a click on its line).
    ///
    /// # Parameters
    /// - `index`: the place in the newest-to-oldest list.
    /// - `cx`: the view context.
    // TEST:find::tests[a_stale_row_is_not_followed]
    fn find_pick(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(view) = self.find_view(cx) else {
            return;
        };
        // The row on show was read a moment ago and the terminal goes on printing: follow the click only when the match
        // at that place is still the one the row shows. Otherwise the list is read again and the person looks once more,
        // instead of landing on another match.
        let shown = self
            .search
            .as_ref()
            .and_then(|panel| panel.find_lines.iter().find(|line| line.index == index))
            .cloned();
        let now = view.read(cx).find_lines(index, 1).into_iter().next();
        if !find::same_row(shown.as_ref(), now.as_ref()) {
            self.find_refresh(cx);
            cx.notify();
            return;
        }
        view.update(cx, |view, cx| view.find_select(index, cx));
    }

    /// Goes to another match.
    ///
    /// # Parameters
    /// - `previous`: `false` for the next match up (older), `true` for the one down (newer).
    /// - `cx`: the view context.
    pub(super) fn find_step(&mut self, previous: bool, cx: &mut Context<Self>) {
        // The list follows the selected match again, so that the new one shows.
        if let Some(panel) = self.search.as_mut() {
            panel.find_scroll.follow();
        }
        if let Some(view) = self.find_view(cx) {
            view.update(cx, |view, cx| view.find_step(previous, cx));
        }
    }

    /// Starts the search again in a terminal that was attached anew (the old view and its search went with the old
    /// connection), when the find page shows its pane.
    ///
    /// # Parameters
    /// - `address`: the pane that was attached.
    /// - `cx`: the view context.
    pub(super) fn find_again(&mut self, address: &str, cx: &mut Context<Self>) {
        let Some(panel) = self.search.as_ref() else {
            return;
        };
        if panel.page != search_area::Page::Find || panel.find_pane.as_deref() != Some(address) {
            return;
        }
        // What was searched before the connection was lost, not what is typed now: a regular expression that waits for
        // Enter must not be searched by this.
        let Some(sent) = panel.find_sent.clone() else {
            return;
        };
        let regex = self.find_reads_patterns(address, cx);
        if let Some(view) = self.panes.get(address).map(|pane| pane.view.clone()) {
            view.update(cx, |view, cx| view.find_set(&sent.words, regex, cx));
        }
    }

    /// Whether the pane that the find page searches has gone for good (closed, not just attached anew after a lost
    /// connection): neither the world nor the attached terminals list it. The page has nothing to search then.
    ///
    /// # Returns
    /// `true` when the panel is on the find page and its pane is gone.
    pub(super) fn find_pane_gone(&self) -> bool {
        let Some(panel) = self.search.as_ref() else {
            return false;
        };
        if panel.page != search_area::Page::Find {
            return false;
        }
        let Some(pane) = panel.find_pane.as_deref() else {
            return false;
        };
        !self.panes.contains_key(pane) && !self.model.pane_keys().iter().any(|key| key == pane)
    }

    /// Forgets the words (and the choice of reading them as a pattern) of panes that are gone. Called every frame, and
    /// does nothing when none was ever kept.
    pub(super) fn prune_finds(&mut self) {
        if self.find_words.is_empty() && self.find_regex.is_empty() {
            return;
        }
        let alive: HashSet<String> = self
            .model
            .pane_keys()
            .into_iter()
            .chain(self.panes.keys().cloned())
            .collect();
        self.find_words.retain(|address, _| alive.contains(address));
        self.find_regex.retain(|address| alive.contains(address));
    }

    /// What the field row of the find page shows at the right of the text: the count of matches (or what the words wait
    /// for), the button that searches a regular expression that was typed, and the two buttons that step through the
    /// matches.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// The row's end.
    // TEST:find::tests[the_label_follows_the_search, a_waiting_search_says_what_it_waits_for]
    pub(super) fn find_tail(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette.clone();
        let view = self.find_view(cx);
        let pane = self
            .search
            .as_ref()
            .and_then(|panel| panel.find_pane.clone());
        let regex = pane
            .as_deref()
            .is_some_and(|pane| self.find_reads_patterns(pane, cx));
        let (typed, hold) = match self.search.as_ref() {
            Some(panel) => {
                let words = panel.input.read(cx).value();
                (
                    !words.is_empty(),
                    find::hold(panel.find_sent.as_ref(), &words, regex),
                )
            }
            None => (false, find::Hold::None),
        };
        let label = match &view {
            Some(view) => {
                let view = view.read(cx);
                find::label(typed, view.find_progress(), view.find_problem(), hold)
            }
            None => FindLabel::Empty,
        };
        let words: SharedString = match label {
            FindLabel::Empty => SharedString::default(),
            FindLabel::Searching(0) => t("desktop.find.searching"),
            FindLabel::Searching(total) => format!("{total}+").into(),
            FindLabel::NoMatch => t("desktop.find.none"),
            FindLabel::Of(at, total) => format!("{at} / {total}").into(),
            FindLabel::Matches(total) => tf("desktop.find.matches", &[&total]),
            FindLabel::BadPattern => t("desktop.find.badPattern"),
            FindLabel::Failed => t("desktop.find.failed"),
            FindLabel::Confirm => t("desktop.find.confirm"),
        };
        // What went wrong (nothing found, a pattern that is not one, a failed read) shows in the warning colour.
        let none = matches!(
            label,
            FindLabel::NoMatch | FindLabel::BadPattern | FindLabel::Failed
        );
        // The button that searches a typed expression shows while words are read as one; it is lit while the expression
        // waits for it.
        let go = regex.then(|| {
            let button = self.find_button("go", IconName::Check, "desktop.find.go", cx);
            let button = if hold == find::Hold::Enter {
                button.bg(p.accent).text_color(p.accent_foreground)
            } else {
                button
            };
            button.on_click(cx.listener(|this, _, _window, cx| {
                cx.stop_propagation();
                this.find_search(cx);
            }))
        });
        let up = self
            .find_button("up", IconName::ChevronUp, "desktop.find.up", cx)
            .on_click(cx.listener(|this, _, _window, cx| {
                cx.stop_propagation();
                this.find_step(false, cx);
            }));
        let down = self
            .find_button("down", IconName::ChevronDown, "desktop.find.down", cx)
            .on_click(cx.listener(|this, _, _window, cx| {
                cx.stop_propagation();
                this.find_step(true, cx);
            }));
        h_flex()
            .gap_1()
            .items_center()
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(if none {
                        p.blocked
                    } else if label == FindLabel::Confirm {
                        p.accent
                    } else {
                        p.muted
                    })
                    .child(words),
            )
            .children(go)
            .child(up)
            .child(down)
            .into_any_element()
    }

    /// Switches the find page of the shown pane between searching the words as they are and as a regular expression,
    /// and searches again.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    // TEST: none; checked in a real window (docs/design.md, "Find in the terminal")
    fn find_toggle_regex(&mut self, cx: &mut Context<Self>) {
        let Some(pane) = self
            .search
            .as_ref()
            .and_then(|panel| panel.find_pane.clone())
        else {
            return;
        };
        let on = !self.find_regex.remove(&pane);
        if on {
            self.find_regex.insert(pane);
        }
        // The same words, read the other way. Switching to plain words searches at once (a click is not a burst of typing);
        // switching to a pattern clears the plain matches and waits for Enter.
        if on {
            self.find_changed(cx);
        } else {
            self.find_search(cx);
        }
    }

    /// The line under the field that says how far the search sees: only the screen on show, while a full-screen program
    /// has the alternate screen (what it scrolled away is in the program alone).
    ///
    /// # Parameters
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// The line, or `None` when the history is searched, too.
    // TEST: none; checked in a real window (docs/design.md, "Regular expression on the alternate screen")
    pub(super) fn find_note(&self, cx: &mut Context<Self>) -> Option<Div> {
        let view = self.find_view(cx)?;
        view.read(cx).find_only_screen().then(|| {
            div()
                .h(self.ui(NOTE_HEIGHT))
                .px_3()
                .truncate()
                .text_xs()
                .text_color(self.palette.muted)
                .child(t("desktop.find.onlyScreen"))
        })
    }

    /// The switch to a regular expression, for the row of the field right after the magnifier: shown only where the
    /// pane can be searched for a pattern (the choice is kept per pane).
    ///
    /// # Parameters
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// The switch with its click action, or `None` when the pane cannot be searched for a pattern.
    // TEST: none; checked in a real window (docs/design.md, "Regular expression and a longer list")
    pub(super) fn find_head(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let can_regex = self
            .find_view(cx)
            .is_some_and(|view| view.read(cx).find_can_regex());
        let regex = self
            .search
            .as_ref()
            .and_then(|panel| panel.find_pane.as_deref())
            .is_some_and(|pane| self.find_reads_patterns(pane, cx));
        can_regex.then(|| {
            self.find_toggle(regex, cx)
                .on_click(cx.listener(|this, _, _window, cx| {
                    cx.stop_propagation();
                    this.find_toggle_regex(cx);
                }))
        })
    }

    /// The button that switches the pattern reading on and off: a `.*` in a bordered box, solid in the accent colour while
    /// the words are read as a regular expression.
    ///
    /// # Parameters
    /// - `on`: whether the words are read as a pattern now.
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// The button, without its click action.
    fn find_toggle(&self, on: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = &self.palette;
        let id = "find-regex".to_owned();
        let button = div()
            .id(SharedString::from(id.clone()))
            .h(self.ui(SWITCH_SIDE))
            .min_w(self.ui(SWITCH_SIDE))
            .px(self.ui(6.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_md()
            .border_1()
            .text_sm()
            .font_weight(FontWeight::BOLD)
            .cursor_pointer()
            .tip(self, cx, id, t("desktop.find.regex"))
            // A pattern reads as code, and the same two characters are the same in every language.
            .child(SharedString::from(".*"));
        if on {
            button
                .bg(p.accent)
                .border_color(p.accent)
                .text_color(p.accent_foreground)
        } else {
            button
                .border_color(p.border)
                .text_color(p.foreground)
                .hover(|s| s.bg(p.hover))
        }
    }

    /// The lines of the matches that fit, the older ones above the newer ones, the selected one coloured; the words
    /// that were searched for (or what the pattern matches) stand out in each line. A click on a line goes to that
    /// match. At the right edge a bar shows which part of all the matches is on show; it can be pressed and dragged.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// The list.
    // TEST:find::tests[a_snippet_marks_every_match_and_keeps_the_first_in_sight, a_snippet_marks_what_a_pattern_matches, the_thumb_follows_the_pointer_and_the_list_the_thumb]
    pub(super) fn find_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette.clone();
        let panel = self.search.as_ref();
        let needle = panel
            .map(|panel| panel.input.read(cx).value().to_string())
            .unwrap_or_default();
        let progress = self.find_view(cx).map(|view| view.read(cx).find_progress());
        let selected = progress.and_then(|progress| progress.selected);
        // What the marks follow: the pattern when the words are read as one (nothing is marked for a pattern that is
        // not valid; the search refused it, so there is no line anyway), the words as they are otherwise.
        let regex = panel
            .and_then(|panel| panel.find_pane.as_deref())
            .is_some_and(|pane| self.find_reads_patterns(pane, cx));
        let matcher = if regex {
            Matcher::pattern(&needle).unwrap_or_else(|| Matcher::literal(""))
        } else {
            Matcher::literal(&needle)
        };
        let capacity = self.find_rows();
        // The lines were read for the window as it was; a window that has shrunk since keeps the newest of them.
        let lines: Vec<SearchLine> = panel
            .map(|panel| panel.find_lines.iter().take(capacity).cloned().collect())
            .unwrap_or_default();
        // The places on show, for the bar (the lines come newest first, so their places run upward from the first).
        let shown = lines
            .first()
            .map(|first| first.index..first.index + lines.len());
        let thumb = progress
            .zip(shown)
            .and_then(|(progress, shown)| find::thumb(progress.total, &shown));
        // A line can only be gone to once the search has counted every match; until then it is drawn plain (no pointer,
        // no hover), because a click would do nothing.
        let ready = progress.is_some_and(|progress| progress.complete);
        // The list is newest first; the terminal reads the other way, so the rows are turned round.
        let rows = lines.into_iter().rev().map(|line| {
            let index = line.index;
            let shown = find::snippet(&line.text, &matcher);
            let marks = shown
                .marks
                .iter()
                .map(|range| {
                    (
                        range.clone(),
                        HighlightStyle {
                            color: Some(p.accent),
                            font_weight: Some(FontWeight::BOLD),
                            ..Default::default()
                        },
                    )
                })
                .collect::<Vec<_>>();
            let row = h_flex()
                .id(SharedString::from(format!("find-line-{index}")))
                .h(self.ui(LINE_HEIGHT))
                .px_3()
                .gap_2()
                .items_center();
            let row = if ready {
                row.cursor_pointer()
                    .hover(|s| s.bg(p.hover))
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        cx.stop_propagation();
                        this.find_pick(index, cx);
                    }))
            } else {
                row
            };
            let row = row
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_sm()
                        .text_color(p.foreground)
                        .child(StyledText::new(shown.text).with_highlights(marks)),
                )
                .child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(p.muted)
                        .child(SharedString::from((index + 1).to_string())),
                );
            if selected == Some(index) {
                row.bg(p.selected)
            } else {
                row
            }
        });
        // The bar: a track along the right edge (a press on it puts the list there, a drag moves it) with the thumb in it.
        let bar = thumb.map(|thumb| {
            div()
                .id("find-scroll")
                .absolute()
                .top_0()
                .bottom_0()
                .right(self.ui(BAR_GAP))
                .w(self.ui(BAR_WIDTH))
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.find_bar_at(event.position.y, cx);
                    }),
                )
                // The picture that follows the pointer is none: the thumb itself moves.
                .on_drag(FindScrollDrag, |_, _, _, cx| cx.new(|_| NoGhost))
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(relative(thumb.top))
                        .h(relative(thumb.length))
                        .rounded_full()
                        .bg(p.muted.opacity(0.5)),
                )
        });
        div()
            .relative()
            .border_t_1()
            .border_color(p.border)
            // The list's own bounds are kept for the bar; the height is the rows drawn plus the padding.
            .child(self.track(LIST_KEY))
            .child(v_flex().py_1().children(rows))
            .children(bar)
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<FindScrollDrag>, _, cx| {
                    this.find_bar_at(event.event.position.y, cx);
                }),
            )
            .into_any_element()
    }

    /// One small button of the find page, without its click action.
    ///
    /// # Parameters
    /// - `name`: the button's own name (part of its id).
    /// - `icon`: its picture.
    /// - `tip`: the key of the text of its hover hint.
    /// - `cx`: the view context.
    fn find_button(
        &self,
        name: &str,
        icon: IconName,
        tip: &str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = &self.palette;
        let id = format!("find-{name}");
        div()
            .id(SharedString::from(id.clone()))
            .size(self.ui(BUTTON_SIDE))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_sm()
            .text_color(p.muted)
            .hover(|s| s.bg(p.hover).text_color(p.foreground))
            .cursor_pointer()
            .tip(self, cx, id, t(tip))
            .child(Icon::new(icon).size_3p5())
    }
}
