//! The commander's settings on the settings page: asks the chosen machine for them and sends the person's changes to it.
//! What is asked and how the answer is read is in `commander_settings`.
use super::*;
use crate::commander_settings::{self, Change, Found};

impl DogrApp {
    /// Reads the settings of the commander on the chosen machine, or changes them, off the window's thread, and shows the
    /// answer on the settings page. While a change is on its way nothing else is asked: its answer is the newest anyway.
    ///
    /// # Parameters
    /// - `change`: what the person changed; `None` only reads.
    /// - `window`: the window (the answer arrives in it and the panel is redrawn).
    /// - `cx`: the view context.
    // TEST:commander_settings::tests (the answers); the page itself is checked in a real window
    pub(super) fn ask_commander(
        &mut self,
        change: Option<Change>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.commander_page.saving {
            return;
        }
        let chosen = self.model.selected_machine().and_then(|machine| {
            let handle = self.exec_handle(&machine.id)?;
            Some((machine.id.clone(), self.machine_title(machine), handle))
        });
        let Some((machine, title, handle)) = chosen else {
            self.commander_page = CommanderPage::default();
            return;
        };
        let title = title.to_string();
        // A change belongs to the machine the page shows. If another one was chosen meanwhile, its settings are read instead.
        let same = self.commander_page.machine.as_ref() == Some(&title);
        let change = change.filter(|_| same);
        if change.is_none() {
            self.commander_page.found = Found::Waiting;
        }
        self.commander_page.machine = Some(title.clone());
        self.commander_page.saving = change.is_some();
        cx.spawn_in(window, async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move {
                    commander_settings::ask(handle.as_ref(), &machine, change.as_ref())
                })
                .await;
            let _ = this.update_in(cx, |app, window, cx| {
                // The answer of a machine that is not on the page any more is dropped.
                if app.commander_page.machine.as_ref() == Some(&title) {
                    app.commander_page.found = found;
                    app.commander_page.saving = false;
                    app.refresh_settings(window, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
