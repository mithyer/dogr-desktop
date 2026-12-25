//! Updating herdr-core from the settings page: the "Update now" button.
//!
//! The start already updates an older core by itself (`session::connect`). This is for when that could not be done (no
//! network at that moment, a mirror that was down) or the person wants to try again without restarting first. `hc update`
//! swaps the program and restarts the core of the session; the terminals keep running (herdr-core's own words: "Swap
//! this hc for another build and restart (terminals keep running)"). The connection of this window to the core ends with
//! that restart, so after a good update the window starts itself again, like the "Restart now" of the session choice:
//! it is the same step as at the start and needs no second way to follow a core that was restarted under it.
//!
//! Updating dogr-backend is the same button, but nothing does it unasked: `dgrn` has no start-time check, and its update
//! restarts the core, so the window only says when a connected core is older than tested ([`DogrApp::backend_toast`], rules
//! in `crate::backend_toast`) and runs `dgrn update` for the sessions of the person's list when "Update now" is pressed
//! ([`DogrApp::update_dgrn_now`]).
//!
//! The corner of the window where the reminders stand ([`DogrApp::toasts`]) is wired here too: the reminder about the
//! questions macOS asks for a dogr-backend (`ui/access_area.rs`) on top, then the one about a core that the start could
//! not update ([`DogrApp::core_toast`], rules in `crate::core_toast`), then the one about an older dogr-backend core, then
//! the one about an older `dgrm` (`ui/dgrm_area.rs`), then the one about a newer Dogr (`ui/app_update_area.rs`).
use super::*;
use crate::backend_toast;
use crate::core_toast;
use crate::session::CoreUpdate;
use dogr_hc::{Launch, dgrn_bin, update};
use gpui_kit::component::Disableable as _;

impl DogrApp {
    /// Runs `hc update` for the core of this window's session, off the window's thread, and starts the window again when
    /// it worked. A failure is kept as [`CoreUpdate::Failed`] and shown by the settings page.
    ///
    /// # Parameters
    /// - `window`: the window (the answer arrives in it and the panel is redrawn).
    /// - `cx`: the view context.
    // TEST:session::tests[the_update_button_is_offered_for_an_older_core_of_the_persons_own]
    pub(super) fn update_core_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A scratch core runs from the installed `hc`: updating that would change the person's own installation.
        if self.scratch || self.core_update == CoreUpdate::Busy {
            return;
        }
        // The core the settings talk about (the one that needs attention), by the session its record names.
        let Some((host, _)) = self.core_focus() else {
            return;
        };
        self.core_update = CoreUpdate::Busy;
        self.refresh_settings(window, cx);
        cx.notify();
        let launch = Launch::session(&host.session);
        let recommended = update::core_recommended();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { update::update_core(&launch, recommended) })
                .await;
            let _ = this.update_in(cx, |app, window, cx| {
                match result {
                    // Whether it changed anything or not, the core that runs now is the one to follow: the start reads
                    // its version again and says what it finds.
                    Ok(_) => {
                        app.core_update = CoreUpdate::Idle;
                        app.restart(cx);
                    }
                    Err(message) => app.core_update = CoreUpdate::Failed(message),
                }
                app.refresh_settings(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Runs `dgrn update` for every session of the person's dogr-backend cores (older ones first), off the window's thread,
    /// and starts the window again when it worked. A failure is kept as [`CoreUpdate::Failed`] in
    /// [`DogrApp::backend_update`] and shown by the backends table and by the reminder.
    ///
    /// The program on disk is one for all sessions; the first call swaps it and restarts that session's core, the later
    /// calls only restart a core that still runs an older build (`dgrn update` finds the program current). The terminals
    /// keep running through the restart, as with `hc update`.
    ///
    /// # Parameters
    /// - `window`: the window (the answer arrives in it and the panel is redrawn).
    /// - `cx`: the view context.
    // TEST:version_note::tests[the_sessions_to_update_start_with_the_older_ones]; update::tests[the_answer_of_dgrn_update_is_read]
    pub(super) fn update_dgrn_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.backend_update == CoreUpdate::Busy {
            return;
        }
        let sessions = self.dgrn_sessions_to_update();
        self.backend_update = CoreUpdate::Busy;
        self.refresh_settings(window, cx);
        cx.notify();
        let recommended = update::dgrn_recommended();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    // The finder looks at the disk, so it runs here and not on the window's thread.
                    if dgrn_bin::ensure().is_none() {
                        return Err(
                            "the dogr-backend program (dgrn) was not found on this computer: install it, then try again"
                                .to_owned(),
                        );
                    }
                    // The first failure ends the run: a later session would fail for the same reason, and the words
                    // of the first one are the useful ones.
                    for session in &sessions {
                        update::update_dgrn(&Launch::dogr_backend_session(session), recommended)?;
                    }
                    Ok(())
                })
                .await;
            let _ = this.update_in(cx, |app, window, cx| {
                match result {
                    // The cores that run now are the ones to follow: the start connects to them again.
                    Ok(()) => {
                        app.backend_update = CoreUpdate::Idle;
                        app.restart(cx);
                    }
                    Err(message) => app.backend_update = CoreUpdate::Failed(message),
                }
                app.refresh_settings(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The bottom right corner of the window: the reminders that are showing, stacked with the most urgent on top (a
    /// question macOS is asking for a terminal's program, which holds that terminal up; then the core that could not be
    /// updated; then a dogr-backend core that is older than tested; then an older `dgrm`; then the one-time suggestion of
    /// Full Disk Access; then a newer Dogr). The corner takes no clicks itself; each card does.
    ///
    /// # Parameters
    /// - `cx`: the view context (the click handlers).
    ///
    /// # Returns
    /// The corner; `None` when no reminder shows.
    // TEST:access_toast::tests (the question card and the suggestion), core_toast::tests, backend_toast::tests, dgrm_tool::tests, update_toast::tests (what shows); the stacking is checked in a real window
    pub(super) fn toasts(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let cards: Vec<AnyElement> = [
            self.access_toast(cx),
            self.core_toast(cx),
            self.backend_toast(cx),
            self.dgrm_toast(cx),
            self.advice_toast(cx),
            self.update_toast(cx),
        ]
        .into_iter()
        .flatten()
        .collect();
        if cards.is_empty() {
            return None;
        }
        Some(
            div()
                .id("toasts")
                .absolute()
                .bottom(self.ui(16.0))
                .right(self.ui(16.0))
                .w(self.ui(320.0))
                .max_w_full()
                .flex()
                .flex_col()
                .gap_2()
                .children(cards)
                .into_any_element(),
        )
    }

    /// The reminder about a herdr-core that is older than the recommended version and could not be updated at the start:
    /// it says so, shows why in small text, and has "Open Settings" (where "Update now" and the command for doing it by
    /// hand are) and a close cross that silences it until the next start.
    ///
    /// # Parameters
    /// - `cx`: the view context (the click handlers).
    ///
    /// # Returns
    /// The card; `None` when the start did not fail to update a core, or the person closed it.
    // TEST:core_toast::tests[only_a_failed_update_shows_the_reminder, a_closed_reminder_stays_closed]; the drawing is checked in a real window
    fn core_toast(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let toast = core_toast::plan(&self.core_versions(), self.core_toast_dismissed)?;
        let text = tf(
            "desktop.core.updateFailedStatus",
            &[&toast.current, &toast.recommended],
        );
        // Closing silences the reminder until the next start.
        let close = self.toast_close("toast-core-close", cx, |this| {
            this.core_toast_dismissed = true;
        });
        let buttons = h_flex().gap_2().items_center().child(
            Button::new("toast-core-settings")
                .primary()
                .small()
                .label(t("add.scan.openSettings"))
                .on_click(cx.listener(|this, _, window, cx| {
                    // The person is going where the answer is, so the reminder has done its work.
                    this.core_toast_dismissed = true;
                    let anchor = this.trigger(GEAR_KEY, window);
                    this.open_settings(anchor, window, cx);
                })),
        );
        Some(self.toast_card(
            "core-toast",
            text,
            true,
            Some(toast.reason).filter(|reason| !reason.is_empty()),
            close,
            buttons,
        ))
    }

    /// The reminder about a dogr-backend core that is older than the version Dogr was tested with. It says which version
    /// runs, has "Update now" (the same update as the backends table) and a close cross that silences it until the next
    /// start. While the update runs the button waits; a failure turns the card red and shows the words of `dgrn update`.
    ///
    /// # Parameters
    /// - `cx`: the view context (the click handlers).
    ///
    /// # Returns
    /// The card; `None` when no connected dogr-backend core is older, or the person closed it.
    // TEST:backend_toast::tests[an_older_core_shows_the_reminder, a_closed_reminder_stays_closed]; the drawing is checked in a real window
    fn backend_toast(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let toast = backend_toast::plan(
            &self.older_cores(),
            &self.backend_update,
            self.backend_toast_dismissed,
        )?;
        let text = tf(
            "desktop.backend.olderStatus",
            &[&toast.running, &toast.tested],
        );
        // Closing silences the reminder until the next start.
        let close = self.toast_close("toast-backend-close", cx, |this| {
            this.backend_toast_dismissed = true;
        });
        let buttons = h_flex().gap_2().items_center().child(
            Button::new("toast-backend-update")
                .primary()
                .small()
                .disabled(toast.busy)
                .label(if toast.busy {
                    t("desktop.settings.backends.updating")
                } else {
                    t("desktop.settings.core.update")
                })
                .on_click(cx.listener(|this, _, window, cx| this.update_dgrn_now(window, cx))),
        );
        Some(self.toast_card(
            "backend-toast",
            text,
            toast.failure.is_some(),
            toast.failure,
            close,
            buttons,
        ))
    }
}
