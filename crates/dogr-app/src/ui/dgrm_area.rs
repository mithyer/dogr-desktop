//! The wiring of `dgrm` in the components table of the settings and in the reminder about an older one (the rules and the work
//! itself are in [`crate::dgrm_tool`]): looking for it after the start and every few hours, when the settings open and after an
//! install, asking for the newest version, and installing or updating it when a button is pressed. All of it runs off the
//! window's thread, and nothing waits for the backends of the table.
// TEST:dgrm_tool::tests (the rules); the buttons are checked in a real window.
use super::*;
use crate::app_update::CHECK_EVERY;
use crate::backends::Step;
use crate::dgrm_tool::{self, Look, Work};
use gpui_kit::component::Disableable as _;

impl DogrApp {
    /// Looks for `dgrm` a moment after the window opened and then every [`CHECK_EVERY`], so that a newer version is told
    /// without opening the settings. It runs for as long as the window lives.
    ///
    /// # Parameters
    /// - `window`: the window (the answer arrives in it).
    /// - `cx`: the view context.
    pub fn start_dgrm_timer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            let mut wait = dgrm_tool::FIRST_LOOK_DELAY;
            loop {
                cx.background_executor().timer(wait).await;
                wait = CHECK_EVERY;
                let look =
                    this.update_in(cx, |app, window, cx| app.look_for_dgrm(true, window, cx));
                if look.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// The reminder about a newer `dgrm`: which version is there and which one is out, what happens to a commander that is open,
    /// "Update now" (the same update as in the components table) and a close cross that silences it for this version, also
    /// after a restart. A failure turns the card red and says why.
    ///
    /// # Parameters
    /// - `cx`: the view context (the click handlers).
    ///
    /// # Returns
    /// The card; `None` when nothing can be updated, or the person closed it.
    // TEST:dgrm_tool::tests[an_older_dgrm_has_a_reminder, a_closed_reminder_comes_back_for_a_later_version, no_reminder_where_nothing_can_be_updated]; the drawing is checked in a real window
    pub(super) fn dgrm_toast(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let toast = dgrm_tool::toast(&self.dgrm, &self.settings.dgrm_reminder_closed)?;
        let text = tf("desktop.dgrm.newerStatus", &[&toast.current, &toast.newest]);
        let newest = toast.newest;
        let close = self.toast_close("toast-dgrm-close", cx, move |this| {
            this.settings.dgrm_reminder_closed = newest.clone();
            this.save_settings();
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
    /// - `by_itself`: nobody asked for this look. It then goes on with the question for the newest version, but only for a
    ///   `dgrm` that Dogr could update and while the person lets Dogr look for updates by itself.
    /// - `window`: the window (the answer arrives in it and the panel is redrawn).
    /// - `cx`: the view context.
    pub(super) fn look_for_dgrm(
        &mut self,
        by_itself: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
                let ours = matches!(&look, Some(Look { ours: true, .. }));
                app.dgrm.look = Some(look);
                if by_itself && ours && app.settings.update_check {
                    app.ask_for_newest_dgrm(window, cx);
                }
                app.refresh_settings(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Asks GitHub for the newest version of `dgrm` and shows it. Without an answer everything stays as it is; the next question
    /// comes by itself or with the settings.
    ///
    /// # Parameters
    /// - `window`: the window (the answer arrives in it and the panel is redrawn).
    /// - `cx`: the view context.
    pub(super) fn ask_for_newest_dgrm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dgrm.asking {
            return;
        }
        self.dgrm.asking = true;
        cx.spawn_in(window, async move |this, cx| {
            let newest = cx
                .background_executor()
                .spawn(async { dgrm_tool::newest_here() })
                .await;
            let _ = this.update_in(cx, |app, window, cx| {
                app.dgrm.asking = false;
                if newest.is_some() {
                    app.dgrm.newest = newest;
                }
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
                        app.look_for_dgrm(false, window, cx);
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
