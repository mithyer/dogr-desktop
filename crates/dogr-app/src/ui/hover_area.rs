//! The hover hints of the main window's first-level buttons: which button the pointer rests on, the wait before the
//! hint shows, and the drawing of the hint (a dark bubble with an arrow that points at the button, see
//! `pop_window::Hint::hover`). The colours and the delay are in `crate::hover_tip`.
//!
//! A button asks for a hint with [`AppTip::tip`] in its builder chain; nothing else is needed. The hint shows after the
//! pointer has rested on the button for [`SHOW_DELAY`] and goes away when the pointer leaves it or anything is pressed.
//! Buttons inside pop windows and dialogs do not ask for one.
//!
//! A text that is cut with an ellipsis asks for the same hint through [`DogrApp::clipped`]: the hint shows the whole
//! text, and, when a click on the text does something, a second line says what. A text that fits shows nothing.
//!
//! A text whose click opens a window (the details of a machine, a space or a pane) is underlined while the pointer is
//! on it ([`Link::link`]); a text whose click only chooses or unfolds something is not.

use super::*;
use crate::hover_tip::{self, SHOW_DELAY};

/// The button the pointer is on (and, once the wait is over, whose hint is on screen).
pub(super) struct HoverState {
    /// The name of the button's tracked place (see `DogrApp::track`), where the arrow points.
    key: String,
    /// What the button does (or, for a cut text, the whole text).
    text: SharedString,
    /// What a click does, shown as a second line (only a cut text that can be clicked has one).
    note: Option<SharedString>,
    /// Whether the wait is over and the hint is drawn.
    shown: bool,
}

/// Gives a button of the main window a hover hint.
pub(super) trait AppTip: StatefulInteractiveElement + ParentElement + Sized {
    /// Makes the element show a hint with `text` after the pointer has rested on it for a moment.
    ///
    /// # Parameters
    /// - `app`: the window's state (it notes where the element is drawn).
    /// - `cx`: the view context (the hover handler).
    /// - `key`: a name that is unique among what is on screen (the hint's arrow points at the place of this name).
    /// - `text`: what the button does, in the person's language.
    ///
    /// # Returns
    /// The element, with the hint attached.
    fn tip(
        self,
        app: &DogrApp,
        cx: &mut Context<DogrApp>,
        key: impl Into<String>,
        text: SharedString,
    ) -> Self {
        let key = format!("tip:{}", key.into());
        self.child(app.track(key.clone())).on_hover(cx.listener(
            move |this, hovered: &bool, _window, cx| {
                this.hover_changed(&key, &text, None, *hovered, cx);
            },
        ))
    }
}

impl<E: StatefulInteractiveElement + ParentElement> AppTip for E {}

/// Marks a text whose click opens a window: it is underlined while the pointer is on it.
pub(super) trait Link: StatefulInteractiveElement + Styled + Sized {
    /// Underlines the element's text while the pointer is on it, and shows the hand cursor.
    ///
    /// The underline comes from the element's own hover style, so it follows the text colour and the text's own place
    /// (not the whole card it sits in). Use it only on a text whose click opens a window (details); a text whose click
    /// only chooses or opens something in place (a card, a row) stays plain.
    ///
    /// # Returns
    /// The element, with the hover underline.
    fn link(self) -> Self {
        self.cursor_pointer().hover(|s| s.underline())
    }

    /// [`Link::link`] when `on` is true, the element as it is otherwise.
    ///
    /// # Parameters
    /// - `on`: whether a click on this text opens a window.
    ///
    /// # Returns
    /// The element.
    fn link_if(self, on: bool) -> Self {
        if on { self.link() } else { self }
    }
}

impl<E: StatefulInteractiveElement + Styled> Link for E {}

impl DogrApp {
    /// The pointer came onto a button or left it. Coming onto a button starts the wait for its hint; leaving it ends the
    /// wait or takes the hint away.
    ///
    /// # Parameters
    /// - `key`: the button's name (as made by [`AppTip::tip`]).
    /// - `text`: what the button does (the whole text of a cut text).
    /// - `note`: what a click does, if it needs saying.
    /// - `hovered`: `true` when the pointer came onto the button, `false` when it left.
    /// - `cx`: the view context (the timer, the redraw).
    fn hover_changed(
        &mut self,
        key: &str,
        text: &SharedString,
        note: Option<&SharedString>,
        hovered: bool,
        cx: &mut Context<Self>,
    ) {
        if hovered {
            if self.hover.as_ref().is_some_and(|h| h.key == key) {
                return;
            }
            self.hover = Some(HoverState {
                key: key.to_owned(),
                text: text.clone(),
                note: note.cloned(),
                shown: false,
            });
            let waiting = key.to_owned();
            // A new task replaces the old one, which cancels it: a pointer that moves on never shows the earlier hint.
            self.hover_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(SHOW_DELAY).await;
                let _ = this.update(cx, |app, cx| {
                    if let Some(hover) = app.hover.as_mut().filter(|h| h.key == waiting) {
                        hover.shown = true;
                        cx.notify();
                    }
                });
            }));
        } else if self.hover.as_ref().is_some_and(|h| h.key == key) {
            // Only the button that owns the state may end it: the pointer may already be on the next button when the
            // previous one reports that it left.
            self.clear_hover(cx);
        }
    }

    /// Ends the wait for a hint and takes a hint that shows away (a press anywhere does this: the person is using the
    /// button now, not asking what it is).
    ///
    /// # Parameters
    /// - `cx`: the view context (asks for a redraw when a hint was on screen).
    pub(super) fn clear_hover(&mut self, cx: &mut Context<Self>) {
        self.hover_task = None;
        if self.hover.take().is_some_and(|h| h.shown) {
            cx.notify();
        }
    }

    /// The hint to draw now, if the pointer has rested on a button long enough.
    ///
    /// # Returns
    /// The hint, or `None` when no hint is due or the button is not on screen.
    pub(super) fn hover_hint(&self) -> Option<Hint> {
        let hover = self.hover.as_ref().filter(|h| h.shown)?;
        let anchor = *self.anchors.borrow().get(&hover.key)?;
        (anchor.size.width > px(0.0)).then(|| {
            Hint::hover(anchor, self.palette.clone(), hover.text.clone())
                .with_note(hover.note.clone())
        })
    }

    /// A text that is cut with an ellipsis when it does not fit its place, and that shows its whole content (and, when
    /// a click on it does something, what that is) in a hover hint while it is cut. A text that fits shows no hint.
    ///
    /// The element has the width its parent gives it (`min_w_0`), keeps one line or at most `lines` lines, and is a
    /// plain `Div`: the caller adds the size, the colour and the weight of the text and a flexible width.
    ///
    /// # Parameters
    /// - `cx`: the view context (the hover handler).
    /// - `key`: a name that is unique among what is on screen (the hint's arrow points at the place of this name).
    /// - `text`: the whole text.
    /// - `lines`: how many lines the text may take before it is cut (1 keeps it on one line).
    /// - `note`: what a click on the text does, as a second line of the hint, or `None` when a click does nothing.
    ///
    /// # Returns
    /// The element.
    // TEST:hover_tip::tests[a_text_is_cut_when_the_drawn_text_differs]
    pub(super) fn clipped(
        &self,
        cx: &mut Context<Self>,
        key: impl Into<String>,
        text: impl Into<SharedString>,
        lines: usize,
        note: Option<SharedString>,
    ) -> Stateful<Div> {
        let text: SharedString = text.into();
        let key = format!("tip:clip:{}", key.into());
        // The engine shapes the text and, when it does not fit, replaces it with the cut one (with the ellipsis); the
        // layout is shared, so the hover handler reads what was drawn.
        let styled = StyledText::new(text.clone());
        let layout = styled.layout().clone();
        let place = div().id(SharedString::from(key.clone())).min_w_0();
        let place = if lines > 1 {
            place.text_ellipsis().line_clamp(lines)
        } else {
            place.truncate()
        };
        place
            .child(styled)
            .child(self.track(key.clone()))
            .on_hover(cx.listener(move |this, hovered: &bool, _window, cx| {
                if *hovered && !hover_tip::is_cut(&text, &layout.text()) {
                    return;
                }
                this.hover_changed(&key, &text, note.as_ref(), *hovered, cx);
            }))
    }
}
