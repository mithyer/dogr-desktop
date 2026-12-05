//! Find in a terminal: the "Find" page of the search panel (Cmd+F, or Ctrl+Shift+F off macOS).
//!
//! The search itself runs in the terminal view (`dogr_term::view::TerminalView::find_set` and the others, on
//! libghostty's search, which also paints the matches); the page owns what the person sees of it: the text that was
//! typed (kept per pane), the line that counts the matches, the buttons that step through them and the keys. What a state
//! of the search says is decided by [`crate::find`]. The panel itself (the field, the pages, the backdrop) is in
//! `ui/search_area.rs`.
//!
//! Behaviour, as in herdr-app: Enter (and the Up key) goes to the next match up (older), Shift+Enter (and the Down key)
//! to the one down (newer), Esc closes the panel, ends the search and gives the keyboard back to the program. A pane
//! remembers what was typed while the page is closed, and the text is searched again when the page is opened again.
//!
//! Under the field the page lists a few matches with the line of the terminal each is on, the selected one in the
//! middle (older ones above, as in the terminal); a click on a line goes to that match.
use super::*;
use crate::find::{self, FindLabel};
use dogr_term::vt::SearchLine;

/// The side of a button of the page at a UI scale of 100 %.
const BUTTON_SIDE: f32 = 22.0;

/// The height of a row of the list of matches at a UI scale of 100 %.
const LINE_HEIGHT: f32 = 28.0;

/// The height of what the panel has besides the rows of the list at a UI scale of 100 %: the row of pages, the field,
/// the list's padding and a margin (a little more than drawn, so the match is never close to the edge).
const FIND_FRAME: f32 = 96.0;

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
        let Some(panel) = self.search.as_mut() else {
            return;
        };
        panel.find_pane = Some(pane.clone());
        let input = panel.input.clone();
        input.update(cx, |state, cx| state.set_value(words.clone(), window, cx));
        if !words.is_empty()
            && let Some(view) = self.find_view(cx)
        {
            view.update(cx, |view, cx| view.find_set(&words, cx));
        }
        self.find_refresh(cx);
    }

    /// Reads the matches the list shows now from the terminal's search. Called when the page opens, when the words
    /// change and whenever the search reports news (a match counted, another one selected).
    ///
    /// # Parameters
    /// - `cx`: the view context.
    // TEST:find::tests[the_list_shows_a_few_matches_around_the_selected_one]
    pub(super) fn find_refresh(&mut self, cx: &mut Context<Self>) {
        self.find_cover(cx);
        let lines = match (self.find_view(cx), self.search.as_ref()) {
            (Some(view), Some(panel)) if !panel.input.read(cx).value().is_empty() => {
                let view = view.read(cx);
                let progress = view.find_progress();
                let wanted = find::window(progress.total, progress.selected);
                view.find_lines(wanted.start, wanted.len())
            }
            _ => Vec::new(),
        };
        if let Some(panel) = self.search.as_mut() {
            panel.find_lines = lines;
        }
    }

    /// Tells the searched terminal how far down the window the panel covers it, so that the match that is selected
    /// is kept below the panel. The panel's lower edge is worked out from the sizes it is drawn with: the top gap, the
    /// row of pages, the field and the room for a full list.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    fn find_cover(&self, cx: &mut Context<Self>) {
        let bottom = self
            .ui(search_area::PANEL_TOP + FIND_FRAME + LINE_HEIGHT * crate::find::LIST_ROWS as f32);
        if let Some(view) = self.find_view(cx) {
            view.update(cx, |view, _| view.find_cover(bottom));
        }
    }

    /// The search of a pane reported news: when the find page shows that pane, its list and count are read again.
    ///
    /// # Parameters
    /// - `address`: the pane whose search changed.
    /// - `cx`: the view context.
    pub(super) fn find_news(&mut self, address: &str, cx: &mut Context<Self>) {
        let showing = self.search.as_ref().is_some_and(|panel| {
            panel.page == search_area::Page::Find && panel.find_pane.as_deref() == Some(address)
        });
        if showing {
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
        if let Some(view) = self.find_view(cx) {
            // The panel no longer covers the screen.
            view.update(cx, |view, cx| {
                view.find_cover(px(0.));
                view.find_end(cx);
            });
        }
    }

    /// Searches again after the words in the field changed (the empty field ends the search).
    ///
    /// # Parameters
    /// - `cx`: the view context.
    pub(super) fn find_changed(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = self.search.as_ref() else {
            return;
        };
        let words = panel.input.read(cx).value();
        if let Some(pane) = panel.find_pane.clone() {
            self.find_words.insert(pane, words.to_string());
        }
        if let Some(view) = self.find_view(cx) {
            view.update(cx, |view, cx| {
                if words.is_empty() {
                    view.find_end(cx);
                } else {
                    view.find_set(&words, cx);
                }
            });
        }
        self.find_refresh(cx);
        cx.notify();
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
        let words = panel.input.read(cx).value();
        if words.is_empty() {
            return;
        }
        if let Some(view) = self.panes.get(address).map(|pane| pane.view.clone()) {
            view.update(cx, |view, cx| view.find_set(&words, cx));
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
        !self.panes.contains_key(pane) && !self.model.addresses().contains(&pane)
    }

    /// Forgets the words of panes that are gone. Called every frame, and does nothing when none was ever kept.
    pub(super) fn prune_finds(&mut self) {
        if self.find_words.is_empty() {
            return;
        }
        let alive: HashSet<String> = self
            .model
            .addresses()
            .into_iter()
            .map(str::to_owned)
            .chain(self.panes.keys().cloned())
            .collect();
        self.find_words.retain(|address, _| alive.contains(address));
    }

    /// What the field row of the find page shows at the right of the text: the count of matches and the two buttons
    /// that step through them.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// The row's end.
    // TEST:find::tests[the_label_follows_the_search]
    pub(super) fn find_tail(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette.clone();
        let view = self.find_view(cx);
        let typed = self
            .search
            .as_ref()
            .is_some_and(|panel| !panel.input.read(cx).value().is_empty());
        let label = match &view {
            Some(view) => find::label(typed, view.read(cx).find_progress()),
            None => FindLabel::Empty,
        };
        let words: SharedString = match label {
            FindLabel::Empty => SharedString::default(),
            FindLabel::Searching(0) => t("desktop.find.searching"),
            FindLabel::Searching(total) => format!("{total}+").into(),
            FindLabel::NoMatch => t("desktop.find.none"),
            FindLabel::Of(at, total) => format!("{at} / {total}").into(),
            FindLabel::Matches(total) => tf("desktop.find.matches", &[&total]),
        };
        let none = label == FindLabel::NoMatch;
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
                    .text_color(if none { p.blocked } else { p.muted })
                    .child(words),
            )
            .child(up)
            .child(down)
            .into_any_element()
    }

    /// The lines of a few matches, the older ones above the newer ones, the selected one coloured; the words that were
    /// searched for stand out in each line. A click on a line goes to that match.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// The list.
    // TEST:find::tests[a_snippet_marks_every_match_and_keeps_the_first_in_sight]
    pub(super) fn find_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette.clone();
        let panel = self.search.as_ref();
        let needle = panel
            .map(|panel| panel.input.read(cx).value().to_string())
            .unwrap_or_default();
        let selected = self
            .find_view(cx)
            .and_then(|view| view.read(cx).find_progress().selected);
        let lines: Vec<SearchLine> = panel
            .map(|panel| panel.find_lines.clone())
            .unwrap_or_default();
        // A line can only be gone to once the search has counted every match; until then it is drawn plain (no pointer,
        // no hover), because a click would do nothing.
        let ready = self
            .find_view(cx)
            .is_some_and(|view| view.read(cx).find_progress().complete);
        // The list is newest first; the terminal reads the other way, so the rows are turned round.
        let rows = lines.into_iter().rev().map(|line| {
            let index = line.index;
            let shown = find::snippet(&line.text, &needle);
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
        v_flex()
            .border_t_1()
            .border_color(p.border)
            .py_1()
            .children(rows)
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
