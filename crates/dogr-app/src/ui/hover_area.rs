//! The hover hints of the main window's first-level buttons: which button the pointer rests on, the wait before the
//! hint shows, and the drawing of the hint (a dark bubble with an arrow that points at the button, see
//! `pop_window::Hint::hover`). The colours and the delay are in `crate::hover_tip`.
//!
//! A button asks for a hint with [`AppTip::tip`] in its builder chain; nothing else is needed. The hint shows after the
//! pointer has rested on the button for [`SHOW_DELAY`] and goes away when the pointer leaves it or anything is pressed.
//! Buttons inside pop windows and dialogs do not ask for one.

use super::*;
use crate::hover_tip::SHOW_DELAY;

/// The button the pointer is on (and, once the wait is over, whose hint is on screen).
pub(super) struct HoverState {
    /// The name of the button's tracked place (see `DogrApp::track`), where the arrow points.
    key: String,
    /// What the button does.
    text: SharedString,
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
                this.hover_changed(&key, &text, *hovered, cx);
            },
        ))
    }
}

impl<E: StatefulInteractiveElement + ParentElement> AppTip for E {}

impl DogrApp {
    /// The pointer came onto a button or left it. Coming onto a button starts the wait for its hint; leaving it ends the
    /// wait or takes the hint away.
    ///
    /// # Parameters
    /// - `key`: the button's name (as made by [`AppTip::tip`]).
    /// - `text`: what the button does.
    /// - `hovered`: `true` when the pointer came onto the button, `false` when it left.
    /// - `cx`: the view context (the timer, the redraw).
    fn hover_changed(
        &mut self,
        key: &str,
        text: &SharedString,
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
        (anchor.size.width > px(0.0))
            .then(|| Hint::hover(anchor, self.palette.clone(), hover.text.clone()))
    }
}
