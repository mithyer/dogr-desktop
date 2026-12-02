//! Updating herdr-core from the settings page: the "Update now" button.
//!
//! The start already updates an older core by itself (`session::connect`). This is for when that could not be done (no
//! network at that moment, a mirror that was down) or the person wants to try again without restarting first. `hc update`
//! swaps the program and restarts the core of the session; the terminals keep running (herdr-core's own words: "Swap
//! this hc for another build and restart (terminals keep running)"). The connection of this window to the core ends with
//! that restart, so after a good update the window starts itself again, like the "Restart now" of the session choice:
//! it is the same step as at the start and needs no second way to follow a core that was restarted under it.
use super::*;
use crate::session::CoreUpdate;
use dogr_hc::Launch;
use dogr_hc::update;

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
        self.core_update = CoreUpdate::Busy;
        self.refresh_settings(window, cx);
        cx.notify();
        let launch = Launch::session(&self.session_name_in_use);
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
}
