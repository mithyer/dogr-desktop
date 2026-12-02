//! The wiring of the pane that the window opens on: what was chosen is kept, and the choice of the last time comes back.
//!
//! The decisions are in `choice.rs` (when to keep, when to wait) and in `Model::restore` (what can come back); this file
//! only reads the selection and the groups, writes `workspace.json` through the store and shows a restored pane.
use super::*;

impl DogrApp {
    /// Keeps the selection when the person changed it since the app left it. Called every frame and at the start of
    /// each new world, before the world can change the selection by itself.
    // TEST:choice::tests[a_choice_the_person_makes_ends_the_waiting]
    pub(super) fn note_choice(&mut self) {
        if let Some(choice) = self.choices.person_chose(&self.model.selection)
            && self.store.remember_choice(choice)
        {
            self.flush_store();
        }
    }

    /// Brings the choice of the last time back when it can come back now, and keeps what the app picked itself. Called
    /// after the app's own picks (the start, and each new world).
    ///
    /// # Parameters
    /// - `cx`: the view context.
    // TEST:choice::tests[a_restore_that_comes_back_keeps_what_was_kept, a_restore_waits_for_a_while_and_then_leaves_the_kept_choice_alone]
    pub(super) fn settle_choice(&mut self, cx: &mut Context<Self>) {
        let before = self.model.selection.clone();
        let keep = match self.choices.wanted().cloned() {
            Some(wanted) => {
                // The machines of the remembered group now; a group that is gone has none.
                let members = wanted.group.as_deref().and_then(|id| {
                    self.visible_groups()
                        .into_iter()
                        .find(|g| g.id == id)
                        .map(|g| g.machines)
                });
                let outcome = self.model.restore(&wanted, members.as_deref());
                self.choices
                    .restored(outcome, std::time::Instant::now(), &self.model.selection)
            }
            None => self.choices.picked(&self.model.selection),
        };
        if let Some(choice) = keep
            && self.store.remember_choice(choice)
        {
            self.flush_store();
        }
        if self.model.selection != before {
            // A restored pane takes the keyboard like a pane that was clicked.
            self.focus_pending = true;
            self.ensure_attached(cx);
            cx.notify();
        }
    }
}
