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
use super::*;
use crate::find::{self, FindLabel};

/// The side of a button of the page at a UI scale of 100 %.
const BUTTON_SIDE: f32 = 22.0;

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
            view.update(cx, |view, cx| view.find_end(cx));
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
        cx.notify();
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
