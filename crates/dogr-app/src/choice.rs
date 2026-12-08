//! What the window opens on: the pane that was chosen when it was closed.
//!
//! The choice (group, machine, space, pane) is written to `workspace.json` whenever the person changes it, and the next
//! start brings it back. Bringing it back is not always possible at the first world: a machine that is reached over
//! ssh joins a moment later, and a choice on it has to wait for it. This module holds the small state machine that
//! decides what to do at each step, as plain data with no window (the model does the choosing, see
//! [`crate::model::Model::restore`], and `ui/choice_area.rs` does the wiring).
//!
//! Rules:
//! - What the app picks by itself (the first pane when nothing is chosen, the neighbour of a closed pane) is kept as
//!   well, but never while a restore is still waiting: the first pane of this computer must not overwrite the
//!   choice that is waiting for a machine that has not joined yet.
//! - A change that the app did not make is the person's: it ends the waiting at once and is kept.
//! - A restore waits [`WAIT`] for its machine. After that it is given up, and the choice that was kept stays as it
//!   is until the person chooses something (the machine may only be offline for a while).
use crate::model::{Remembered, Restored, Selection};
use std::time::{Duration, Instant};

/// How long a restore waits for its machine to join before it is given up.
pub const WAIT: Duration = Duration::from_secs(20);

/// The state of keeping and bringing back the choice.
// TEST:choice::tests
#[derive(Debug)]
pub struct ChoiceMemory {
    /// The choice that is still to be brought back; `None` when none was kept, or it came back, or it was given up.
    wanted: Option<Remembered>,
    /// When the waiting ends.
    deadline: Instant,
    /// Whether the app's own picks are held back from the file (a restore is waiting, or it timed out and the
    /// person has not chosen anything since).
    hold: bool,
    /// The selection as the app itself left it last: a selection that differs from it was changed by the person.
    auto: Selection,
}

impl ChoiceMemory {
    /// A memory at the start of the app.
    ///
    /// # Parameters
    /// - `wanted`: the choice that was kept, if any.
    /// - `now`: the time of the start.
    pub fn new(wanted: Option<Remembered>, now: Instant) -> ChoiceMemory {
        ChoiceMemory {
            hold: wanted.is_some(),
            wanted,
            deadline: now + WAIT,
            auto: Selection::default(),
        }
    }

    /// The choice that waits to be brought back.
    pub fn wanted(&self) -> Option<&Remembered> {
        self.wanted.as_ref()
    }

    /// Takes the keys the saved file's choice got when its old machine names were resolved to machines of the world
    /// ([`crate::store::Store::resolve_legacy`]). The memory was made at the start from the choice as the file had it
    /// then, so without this the choice would keep waiting for a machine key that no world has.
    ///
    /// Only a choice that still waits is replaced: after the person chose something, or after the choice came back or
    /// was given up, the file's choice is not what the window wants any more.
    ///
    /// # Parameters
    /// - `kept`: the choice the file holds now.
    // TEST:choice::tests[a_waiting_choice_takes_the_keys_the_file_got]
    pub fn rekey(&mut self, kept: Option<&Remembered>) {
        if self.wanted.is_some()
            && let Some(kept) = kept
        {
            self.wanted = Some(kept.clone());
        }
    }

    /// Looks at the selection before the app changes it by itself (once per frame, and at the start of a new world).
    ///
    /// # Parameters
    /// - `selection`: the selection now.
    ///
    /// # Returns
    /// The choice to keep when the person changed the selection since the app left it, else `None`.
    pub fn person_chose(&mut self, selection: &Selection) -> Option<Remembered> {
        if self.auto == *selection {
            return None;
        }
        // The person chose: nothing waits any more, and the app's own picks may be kept again.
        self.wanted = None;
        self.hold = false;
        self.auto = selection.clone();
        Some(selection.remembered())
    }

    /// Takes the result of an attempt to bring the choice back.
    ///
    /// # Parameters
    /// - `outcome`: how the attempt ended.
    /// - `now`: the time of the attempt.
    /// - `selection`: the selection after the attempt.
    ///
    /// # Returns
    /// The choice to keep now, if any (a choice that could not come back is replaced by what is on show).
    pub fn restored(
        &mut self,
        outcome: Restored,
        now: Instant,
        selection: &Selection,
    ) -> Option<Remembered> {
        self.auto = selection.clone();
        match outcome {
            Restored::Done => {
                // What is on show is what was kept.
                self.wanted = None;
                self.hold = false;
                None
            }
            Restored::Gone => {
                // The pane is not there any more: what is on show takes its place.
                self.wanted = None;
                self.hold = false;
                Some(selection.remembered())
            }
            Restored::Waiting => {
                if now >= self.deadline {
                    // Given up, but the kept choice stays until the person chooses something.
                    self.wanted = None;
                }
                None
            }
        }
    }

    /// Takes the selection after the app has picked something by itself (no restore is waiting).
    ///
    /// # Parameters
    /// - `selection`: the selection now.
    ///
    /// # Returns
    /// The choice to keep, or `None` while the app's picks are held back.
    pub fn picked(&mut self, selection: &Selection) -> Option<Remembered> {
        self.auto = selection.clone();
        (!self.hold).then(|| selection.remembered())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A selection of a pane on a machine.
    fn on(machine: &str, space: &str, pane: &str) -> Selection {
        Selection {
            machine: Some(machine.to_owned()),
            space: Some(space.to_owned()),
            pane: Some(pane.to_owned()),
            ..Selection::default()
        }
    }

    /// The choice kept for such a selection.
    fn kept(machine: &str, space: &str, pane: &str) -> Remembered {
        on(machine, space, pane).remembered()
    }

    #[test]
    fn a_restore_that_comes_back_keeps_what_was_kept() {
        let t0 = Instant::now();
        let mut memory = ChoiceMemory::new(Some(kept("box", "w1", "box/t3")), t0);
        assert!(memory.wanted().is_some());
        // The first pane of this computer was picked; the machine has not joined: nothing is kept, and it still waits.
        assert_eq!(
            memory.restored(Restored::Waiting, t0, &on("", "sp1", "t1")),
            None
        );
        assert!(memory.wanted().is_some());
        // It joined and the choice is back: nothing new to keep (it is the file's own).
        let back = on("box", "w1", "box/t3");
        assert_eq!(memory.restored(Restored::Done, t0, &back), None);
        assert!(memory.wanted().is_none());
        // From then on the app's own picks are kept.
        let next = on("box", "w1", "box/t4");
        assert_eq!(memory.picked(&next), Some(next.remembered()));
    }

    #[test]
    fn a_choice_the_person_makes_ends_the_waiting() {
        let t0 = Instant::now();
        let mut memory = ChoiceMemory::new(Some(kept("box", "w1", "box/t3")), t0);
        assert_eq!(
            memory.restored(Restored::Waiting, t0, &on("", "sp1", "t1")),
            None
        );
        // Nothing changed since the app left it.
        assert_eq!(memory.person_chose(&on("", "sp1", "t1")), None);
        // A click on another pane is the person's choice: kept, and the waiting is over.
        let clicked = on("", "sp1", "t2");
        assert_eq!(memory.person_chose(&clicked), Some(clicked.remembered()));
        assert!(memory.wanted().is_none());
        // The same choice is not reported twice.
        assert_eq!(memory.person_chose(&clicked), None);
    }

    #[test]
    fn a_restore_waits_for_a_while_and_then_leaves_the_kept_choice_alone() {
        let t0 = Instant::now();
        let mut memory = ChoiceMemory::new(Some(kept("box", "w1", "box/t3")), t0);
        let first = on("", "sp1", "t1");
        assert_eq!(
            memory.restored(
                Restored::Waiting,
                t0 + WAIT - Duration::from_secs(1),
                &first
            ),
            None
        );
        assert!(memory.wanted().is_some());
        // Past the deadline it is given up, but the app's pick still does not replace the kept choice.
        assert_eq!(memory.restored(Restored::Waiting, t0 + WAIT, &first), None);
        assert!(memory.wanted().is_none());
        assert_eq!(memory.picked(&first), None);
        // The person chooses: kept again from then on.
        let clicked = on("", "sp1", "t2");
        assert_eq!(memory.person_chose(&clicked), Some(clicked.remembered()));
        assert_eq!(memory.picked(&clicked), Some(clicked.remembered()));
    }

    #[test]
    fn a_pane_that_is_gone_is_replaced_by_what_is_on_show() {
        let t0 = Instant::now();
        let mut memory = ChoiceMemory::new(Some(kept("", "sp1", "t9")), t0);
        let first = on("", "sp1", "t1");
        assert_eq!(
            memory.restored(Restored::Gone, t0, &first),
            Some(first.remembered())
        );
        assert!(memory.wanted().is_none());
    }

    #[test]
    fn a_waiting_choice_takes_the_keys_the_file_got() {
        let t0 = Instant::now();
        // The choice as the old file had it; the world then resolved the machine, and the file holds the new keys.
        let mut memory = ChoiceMemory::new(Some(kept("legacy|box", "w1", "legacy|box|t3")), t0);
        let resolved = kept("local-core|m-box", "w1", "local-core|m-box|t3");
        memory.rekey(Some(&resolved));
        assert_eq!(memory.wanted(), Some(&resolved));
        // Nothing in the file: the waiting choice stays as it is.
        memory.rekey(None);
        assert_eq!(memory.wanted(), Some(&resolved));
        // A choice that is not waiting any more (it came back) is not brought back by a later change of the file.
        assert_eq!(
            memory.restored(Restored::Done, t0, &on("local-core|m-box", "w1", "x")),
            None
        );
        memory.rekey(Some(&kept("local-core|m-other", "w2", "p")));
        assert!(memory.wanted().is_none());
    }

    #[test]
    fn with_nothing_kept_the_apps_picks_are_kept() {
        let t0 = Instant::now();
        let mut memory = ChoiceMemory::new(None, t0);
        assert!(memory.wanted().is_none());
        let first = on("", "sp1", "t1");
        assert_eq!(memory.picked(&first), Some(first.remembered()));
    }
}
