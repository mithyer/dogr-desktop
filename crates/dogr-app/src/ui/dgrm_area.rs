//! The wiring of `dgrm` in the components table of the settings (the rules and the work itself are in [`crate::dgrm_tool`]):
//! looking for it when the settings open and after an install, and installing or updating it when its button is pressed. Both run
//! off the window's thread, and neither waits for the backends of the table.
// TEST:dgrm_tool::tests (the rules); the buttons are checked in a real window.
use super::*;
use crate::backends::Step;
use crate::dgrm_tool::{self, Work};

impl DogrApp {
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
