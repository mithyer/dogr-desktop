//! The commander's settings on the settings page: asks the chosen machine for them and sends the person's changes to it.
//! What is asked and how the answer is read is in `commander_settings`.
use super::*;
use crate::commander_settings::{self, Change};

impl DogrApp {
    /// Reads the settings of the commander on the chosen machine, or changes them, off the window's thread, and shows the
    /// answer on the settings page. While a change is on its way nothing else is asked of its machine: its answer is the
    /// newest anyway.
    ///
    /// # Parameters
    /// - `change`: what the person changed; `None` only reads.
    /// - `window`: the window (the answer arrives in it and the panel is redrawn).
    /// - `cx`: the view context.
    // TEST:commander_settings::tests (which question is asked and which answer counts); the page is checked in a real window
    pub(super) fn ask_commander(
        &mut self,
        change: Option<Change>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let chosen = self.commander_machine().and_then(|machine| {
            let handle = self.exec_handle(&machine.id)?;
            let title = self.machine_title(machine).to_string();
            Some((machine.id.clone(), title, handle))
        });
        let (shown, handle) = chosen
            .map(|(id, title, handle)| ((id, title), handle))
            .unzip();
        let machine = shown.as_ref().map(|(id, _)| id.clone());
        let Some((request, change)) = self.commander_page.begin(shown, change) else {
            return;
        };
        let (Some(machine), Some(handle)) = (machine, handle) else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move {
                    commander_settings::ask(handle.as_ref(), &machine, change.as_ref())
                })
                .await;
            let _ = this.update_in(cx, |app, window, cx| {
                // The answer to a question that was overtaken is dropped.
                if app.commander_page.answer(request, found) {
                    app.refresh_settings(window, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The machine the commander's page is about: the chosen one, while it is connected and can run a program for the window.
    pub(super) fn commander_machine(&self) -> Option<&Machine> {
        self.model
            .selected_machine()
            .filter(|m| m.connected() && self.exec_handle(&m.id).is_some())
    }
}
