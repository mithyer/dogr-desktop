//! The wiring of `dgrm` in the components table of the settings and in the reminder about an older one (the rules and the work
//! itself are in [`crate::dgrm_tool`]): looking for it once after the start, when the settings open and after an install, and
//! installing or updating it when a button is pressed. Both run off the window's thread, and neither waits for the backends of
//! the table.
// TEST:dgrm_tool::tests (the rules); the buttons are checked in a real window.
use super::*;
use crate::backends::Step;
use crate::commander::DGRM_VERSION;
use crate::dgrm_tool::{self, Work};
use gpui_kit::component::Disableable as _;

impl DogrApp {
    /// Looks for `dgrm` once, a moment after the window opened, so that an older one is told without opening the settings.
    /// Once is enough: the version this Dogr was made for does not change while it runs.
    ///
    /// # Parameters
    /// - `window`: the window (the answer arrives in it).
    /// - `cx`: the view context.
    pub fn look_for_dgrm_soon(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(dgrm_tool::FIRST_LOOK_DELAY)
                .await;
            let _ = this.update_in(cx, |app, window, cx| {
                // The settings may have been opened meanwhile, and that looks, too.
                if app.dgrm.look.is_none() {
                    app.look_for_dgrm(window, cx);
                }
            });
        })
        .detach();
    }

    /// The reminder about a `dgrm` that is older than the one this Dogr was made for: which version is there, what happens to a
    /// commander that is open, "Update now" (the same update as in the components table) and a close cross that silences it
    /// until the next start. A failure turns the card red and says why.
    ///
    /// # Parameters
    /// - `cx`: the view context (the click handlers).
    ///
    /// # Returns
    /// The card; `None` when nothing can be updated, or the person closed it.
    // TEST:dgrm_tool::tests[an_older_dgrm_has_a_reminder, no_reminder_where_nothing_can_be_updated]; the drawing is checked in a real window
    pub(super) fn dgrm_toast(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let toast = dgrm_tool::toast(&self.dgrm, self.dgrm_toast_dismissed)?;
        let text = tf("desktop.dgrm.olderStatus", &[&toast.current, &DGRM_VERSION]);
        // Closing silences the reminder until the next start.
        let close = self.toast_close("toast-dgrm-close", cx, |this| {
            this.dgrm_toast_dismissed = true;
        });
        let buttons = h_flex().gap_2().items_center().child(
            Button::new("toast-dgrm-update")
                .primary()
                .small()
                .disabled(toast.busy)
                .label(if toast.busy {
                    t("desktop.settings.backends.updating")
                } else {
                    t("desktop.settings.core.update")
                })
                .on_click(cx.listener(|this, _, window, cx| {
                    this.install_dgrm(Step::Update, window, cx);
                })),
        );
        let failed = toast.failure.is_some();
        // Without a failure: a commander that is open does not change by itself, and nothing else on the screen says so.
        let small = match toast.failure {
            Some(why) => [Some(why.text().to_string()), why.detail]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join("\n"),
            None => t("desktop.dgrm.olderHint").to_string(),
        };
        Some(self.toast_card("dgrm-toast", text, failed, Some(small), close, buttons))
    }

    /// Looks for `dgrm` on this computer and shows what it found. A look or an install that runs is not joined by another.
    ///
    /// # Parameters
    /// - `window`: the window (the answer arrives in it and the panel is redrawn).
    /// - `cx`: the view context.
    pub(super) fn look_for_dgrm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dgrm.looking || matches!(self.dgrm.work, Work::Running(_)) {
            return;
        }
        self.dgrm.looking = true;
        cx.spawn_in(window, async move |this, cx| {
            let look = cx
                .background_executor()
                .spawn(async { dgrm_tool::look_here() })
                .await;
            let _ = this.update_in(cx, |app, window, cx| {
                app.dgrm.looking = false;
                app.dgrm.look = Some(look);
                app.refresh_settings(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Installs or updates `dgrm` because its button was pressed, then looks again.
    ///
    /// # Parameters
    /// - `step`: which of the two, for the words on the button and of a failure; the work is the same.
    /// - `window`: the window (the answer arrives in it and the panel is redrawn).
    /// - `cx`: the view context.
    pub(super) fn install_dgrm(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.dgrm.work, Work::Running(_)) {
            return;
        }
        self.dgrm.work = Work::Running(step);
        self.refresh_settings(window, cx);
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async { dgrm_tool::install_here() })
                .await;
            let _ = this.update_in(cx, |app, window, cx| {
                match result {
                    Ok(()) => {
                        app.dgrm.work = Work::Idle;
                        // The look before the install is stale now: show the wait until the new one answers.
                        app.dgrm.look = None;
                        app.look_for_dgrm(window, cx);
                    }
                    Err(why) => app.dgrm.work = Work::Failed(step, why),
                }
                app.refresh_settings(window, cx);
                cx.notify();
            });
        })
        .detach();
    }
}
