//! The find bar of a pane: Cmd+F (Ctrl+Shift+F elsewhere) in a terminal opens a small bar at its top right corner.
//!
//! The search itself runs in the terminal view (`dogr_term::view::TerminalView::find_set` and the others, on
//! libghostty's search, which also paints the matches); this module owns the bar: the text field, the line that
//! counts the matches, the buttons, and the keys. What a state of the search says is decided by [`crate::find`].
//!
//! Behaviour, as in herdr-app: Enter goes to the next match up (older), Shift+Enter to the one down (newer), Esc or the
//! cross closes the bar and gives the keyboard back to the program. A pane remembers what was typed while its bar is
//! closed, and the text is searched again when the bar is opened again.
use super::*;
use crate::find::{self, FindLabel};

actions!(
    find,
    [
        /// Closes the find bar of the pane that has the keyboard.
        CloseFind
    ]
);

/// Key context of the bar: the Esc binding only works while the bar (its text field) has the keyboard.
const CONTEXT: &str = "FindBar";

/// The width of the bar at a UI scale of 100 %.
const BAR_WIDTH: f32 = 300.0;

/// The height of the bar at a UI scale of 100 %.
const BAR_HEIGHT: f32 = 30.0;

/// The gap between the bar and the top edge of the screen it covers, at a UI scale of 100 %.
const BAR_TOP: f32 = 6.0;

/// The gap between the bar and the right edge of the screen (room for the scroll bar), at a UI scale of 100 %.
const BAR_RIGHT: f32 = 18.0;

/// The side of a button of the bar at a UI scale of 100 %.
const BUTTON_SIDE: f32 = 22.0;

/// Binds Esc for the find bar. Called once at start.
///
/// # Parameters
/// - `cx`: the application.
pub(super) fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", CloseFind, Some(CONTEXT))]);
}

/// The find bar of one pane. It stays after it is closed, so that the pane remembers what was typed.
pub(super) struct FindBar {
    /// The text field with the words to look for.
    input: Entity<InputState>,
    /// Whether the bar is shown (and the search runs).
    open: bool,
    /// Listens to the text field (a change, Enter); ends with the bar.
    _events: Subscription,
}

impl DogrApp {
    /// Notes that the pane asked for its find bar (the person pressed the shortcut in its terminal). The bar opens at
    /// the next frame, when a window is at hand to give the keyboard to its field.
    ///
    /// # Parameters
    /// - `address`: the pane that asked.
    /// - `cx`: the view context.
    // TEST: none; checked in a real window (docs/design.md, "Find in the terminal")
    pub(super) fn ask_find(&mut self, address: &str, cx: &mut Context<Self>) {
        self.find_pending = Some(address.to_owned());
        cx.notify();
    }

    /// Opens the bar that was asked for, if any. Called at the start of a frame.
    ///
    /// # Parameters
    /// - `window`: the window (the field takes the keyboard).
    /// - `cx`: the view context.
    pub(super) fn open_pending_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(address) = self.find_pending.take() {
            self.open_find(&address, window, cx);
        }
    }

    /// Opens the find bar of a pane: makes its text field the first time, gives it the keyboard with the old words
    /// selected (typing replaces them), and searches for them.
    ///
    /// # Parameters
    /// - `address`: the pane.
    /// - `window`: the window.
    /// - `cx`: the view context.
    // TEST:find::tests[the_label_follows_the_search]; the bar is checked in a real window
    fn open_find(&mut self, address: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.panes.get(address).map(|pane| pane.view.clone()) else {
            return;
        };
        if !self.finds.contains_key(address) {
            let input =
                cx.new(|cx| InputState::new(window, cx).placeholder(t("desktop.find.placeholder")));
            let pane = address.to_owned();
            let events =
                cx.subscribe_in(&input, window, move |this, _, event: &InputEvent, _, cx| {
                    match event {
                        InputEvent::Change => this.find_changed(&pane, cx),
                        // Enter goes on to the next match, Shift+Enter back to the one before.
                        InputEvent::PressEnter { shift, .. } => this.find_step(&pane, *shift, cx),
                        _ => {}
                    }
                });
            self.finds.insert(
                address.to_owned(),
                FindBar {
                    input,
                    open: false,
                    _events: events,
                },
            );
        }
        let Some(bar) = self.finds.get_mut(address) else {
            return;
        };
        bar.open = true;
        let input = bar.input.clone();
        let words = input.read(cx).value();
        if !words.is_empty() {
            view.update(cx, |view, cx| view.find_set(&words, cx));
        }
        let focus = input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        input.update(cx, |state, cx| state.select_all(window, cx));
        // The terminal must not take the keyboard back in this frame.
        self.focus_pending = false;
        cx.notify();
    }

    /// Searches again after the words in the field changed (the empty field ends the search).
    ///
    /// # Parameters
    /// - `address`: the pane whose field changed.
    /// - `cx`: the view context.
    fn find_changed(&mut self, address: &str, cx: &mut Context<Self>) {
        let Some(bar) = self.finds.get(address).filter(|bar| bar.open) else {
            return;
        };
        let words = bar.input.read(cx).value();
        let Some(view) = self.panes.get(address).map(|pane| pane.view.clone()) else {
            return;
        };
        view.update(cx, |view, cx| {
            if words.is_empty() {
                view.find_end(cx);
            } else {
                view.find_set(&words, cx);
            }
        });
        cx.notify();
    }

    /// Goes to another match.
    ///
    /// # Parameters
    /// - `address`: the pane.
    /// - `previous`: `false` for the next match up (older), `true` for the one down (newer).
    /// - `cx`: the view context.
    fn find_step(&mut self, address: &str, previous: bool, cx: &mut Context<Self>) {
        if let Some(view) = self.panes.get(address).map(|pane| pane.view.clone()) {
            view.update(cx, |view, cx| view.find_step(previous, cx));
        }
    }

    /// Closes the find bar of a pane: the matches go, the words stay in the field for the next time, and the
    /// terminal takes the keyboard back.
    ///
    /// # Parameters
    /// - `address`: the pane.
    /// - `cx`: the view context.
    fn close_find(&mut self, address: &str, cx: &mut Context<Self>) {
        if let Some(bar) = self.finds.get_mut(address) {
            bar.open = false;
        }
        if let Some(view) = self.panes.get(address).map(|pane| pane.view.clone()) {
            view.update(cx, |view, cx| view.find_end(cx));
        }
        self.focus_pending = true;
        cx.notify();
    }

    /// Starts the search again in a terminal that was attached anew (the old view and its search went with the old
    /// connection), when its bar is open.
    ///
    /// # Parameters
    /// - `address`: the pane that was attached.
    /// - `cx`: the view context.
    pub(super) fn find_again(&mut self, address: &str, cx: &mut Context<Self>) {
        let Some(bar) = self.finds.get(address).filter(|bar| bar.open) else {
            return;
        };
        let words = bar.input.read(cx).value();
        if words.is_empty() {
            return;
        }
        if let Some(view) = self.panes.get(address).map(|pane| pane.view.clone()) {
            view.update(cx, |view, cx| view.find_set(&words, cx));
        }
    }

    /// Forgets the find bars of panes that are gone. Called every frame, and does nothing when no bar was ever made.
    pub(super) fn prune_finds(&mut self) {
        if self.finds.is_empty() {
            return;
        }
        let alive: HashSet<String> = self
            .model
            .addresses()
            .into_iter()
            .map(str::to_owned)
            .chain(self.panes.keys().cloned())
            .collect();
        self.finds.retain(|address, _| alive.contains(address));
    }

    /// The find bar of a pane, drawn at the top right corner of its screen; `None` while it is closed.
    ///
    /// # Parameters
    /// - `address`: the pane.
    /// - `cx`: the view context.
    // TEST:find::tests[the_label_follows_the_search]
    pub(super) fn find_bar(&self, address: &str, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let bar = self.finds.get(address).filter(|bar| bar.open)?;
        let view = self.panes.get(address)?.view.clone();
        let p = self.palette.clone();
        let typed = !bar.input.read(cx).value().is_empty();
        let label = find::label(typed, view.read(cx).find_progress());
        let words: SharedString = match label {
            FindLabel::Empty => SharedString::default(),
            FindLabel::Searching(0) => t("desktop.find.searching"),
            FindLabel::Searching(total) => format!("{total}+").into(),
            FindLabel::NoMatch => t("desktop.find.none"),
            FindLabel::Of(at, total) => format!("{at} / {total}").into(),
            FindLabel::Matches(total) => tf("desktop.find.matches", &[&total]),
        };
        let none = label == FindLabel::NoMatch;
        let up = self.find_button(address, "up", IconName::ChevronUp, "desktop.find.up", cx);
        let up = up.on_click({
            let pane = address.to_owned();
            cx.listener(move |this, _, _window, cx| {
                cx.stop_propagation();
                this.find_step(&pane, false, cx);
            })
        });
        let down = self.find_button(
            address,
            "down",
            IconName::ChevronDown,
            "desktop.find.down",
            cx,
        );
        let down = down.on_click({
            let pane = address.to_owned();
            cx.listener(move |this, _, _window, cx| {
                cx.stop_propagation();
                this.find_step(&pane, true, cx);
            })
        });
        let close = self.find_button(address, "close", IconName::Close, "common.close", cx);
        let close = close.on_click({
            let pane = address.to_owned();
            cx.listener(move |this, _, _window, cx| {
                cx.stop_propagation();
                this.close_find(&pane, cx);
            })
        });
        let escape = address.to_owned();
        Some(
            h_flex()
                .id(SharedString::from(format!("find-bar-{address}")))
                .key_context(CONTEXT)
                .on_action(cx.listener(move |this, _: &CloseFind, _window, cx| {
                    this.close_find(&escape, cx);
                }))
                .absolute()
                .top(self.ui(BAR_TOP))
                .right(self.ui(BAR_RIGHT))
                .w(self.ui(BAR_WIDTH))
                .h(self.ui(BAR_HEIGHT))
                .px_1()
                .gap_1()
                .items_center()
                .rounded_md()
                .border_1()
                .border_color(p.border)
                .bg(p.chrome)
                // The bar is in front of the screen: a press on it must not select text or reach the program.
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&bar.input).appearance(false).bordered(false)),
                )
                .child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(if none { p.blocked } else { p.muted })
                        .child(words),
                )
                .child(up)
                .child(down)
                .child(close),
        )
    }

    /// One small button of the find bar, without its click action.
    ///
    /// # Parameters
    /// - `address`: the pane (part of the button's id).
    /// - `name`: the button's own name (part of its id).
    /// - `icon`: its picture.
    /// - `tip`: the key of the text of its hover hint.
    /// - `cx`: the view context.
    fn find_button(
        &self,
        address: &str,
        name: &str,
        icon: IconName,
        tip: &str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = &self.palette;
        let id = format!("find-{name}-{address}");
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
