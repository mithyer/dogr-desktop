//! The note that says another window has set a terminal's size.
//!
//! A terminal that several windows show (this app and another one, on this computer or over the network) has one
//! size: that of the window it was used in last (clicked, typed or scrolled in). When another window has the size, the
//! program draws for a grid that is not this window's, and its screen looks garbled here. The pane then shows a small
//! note, "click to use this window's size", which gives this window the size again.
//!
//! This module holds only the decision of when the note shows, as plain data with no window: the sizes come from
//! the core (`Pane::cols`, `Pane::rows`) and from the view (its grid), and the time from the caller.
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// How long a difference between the core's size and this window's grid must last before the note shows. A drag of
/// the window's border or of a divider changes the grid many times a second, and the core's answer comes a moment
/// after the window has rested (the view waits 150 ms, then the core reports the new size), so a shorter wait would
/// flash the note at every resize.
pub const SHOW_AFTER: Duration = Duration::from_millis(1500);

/// A size in columns and rows.
pub type Grid = (u16, u16);

/// Whether another window has set the size of a terminal: the core's size is known and is not this window's grid.
///
/// # Parameters
/// - `core`: the size the core reports; `None`, or a side of 0, means unknown, which counts as no difference.
/// - `here`: the grid of this window's view.
// TEST:size_note::tests[only_a_known_other_size_is_elsewhere]
pub fn elsewhere(core: Option<Grid>, here: Grid) -> bool {
    core.is_some_and(|core| core.0 > 0 && core.1 > 0 && core != here)
}

/// One pane's difference that is being timed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Seen {
    /// The size the core says the terminal has.
    core: Grid,
    /// The grid of this window's view.
    here: Grid,
    /// When this pair was first seen; a change of either size starts it again.
    since: Instant,
}

/// The differences of the panes that are on show, and how long each has lasted.
// TEST:size_note::tests
#[derive(Debug, Default)]
pub struct SizeNotes {
    /// Pane address to its timed difference. A pane whose sizes agree has no entry.
    seen: HashMap<String, Seen>,
}

impl SizeNotes {
    /// Looks at the panes that are on show now, once per frame.
    ///
    /// A pane whose core size is unknown (the core did not say, or said 0) or equals the view's grid has no
    /// difference. A pane that is not in `panes` is forgotten (it is not on show any more), so the map cannot grow
    /// during a long session.
    ///
    /// # Parameters
    /// - `panes`: for each pane on show: its address, the size the core reports (`None` when unknown) and the grid
    ///   of its view.
    /// - `now`: the time of the look.
    ///
    /// # Returns
    /// How long to wait before looking again, when a difference exists but has not lasted long enough to show; `None`
    /// when nothing waits.
    pub fn look(
        &mut self,
        panes: impl IntoIterator<Item = (String, Option<Grid>, Grid)>,
        now: Instant,
    ) -> Option<Duration> {
        let mut next: HashMap<String, Seen> = HashMap::new();
        let mut wait: Option<Duration> = None;
        for (address, core, here) in panes {
            let Some(core) = core.filter(|_| elsewhere(core, here)) else {
                continue;
            };
            // The same pair as before keeps its start; a new pair starts the wait again.
            let since = match self.seen.get(&address) {
                Some(old) if old.core == core && old.here == here => old.since,
                _ => now,
            };
            let quiet = now.saturating_duration_since(since);
            if quiet < SHOW_AFTER {
                let rest = SHOW_AFTER - quiet;
                wait = Some(wait.map_or(rest, |w| w.min(rest)));
            }
            next.insert(address, Seen { core, here, since });
        }
        self.seen = next;
        wait
    }

    /// Hides the note of a pane at once (the person asked for this window's size) and starts its wait again, so the
    /// note does not stay on show in the moment before the core reports the new size.
    ///
    /// # Parameters
    /// - `address`: the pane.
    pub fn forget(&mut self, address: &str) {
        self.seen.remove(address);
    }

    /// The sizes to write in the note of a pane.
    ///
    /// # Parameters
    /// - `address`: the pane.
    /// - `now`: the time of drawing.
    ///
    /// # Returns
    /// The size the core reports, when the difference has lasted [`SHOW_AFTER`]; `None` when the note stays away.
    pub fn shown(&self, address: &str, now: Instant) -> Option<Grid> {
        let seen = self.seen.get(address)?;
        (now.saturating_duration_since(seen.since) >= SHOW_AFTER).then_some(seen.core)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One pane as `look` takes it.
    fn pane(core: Option<Grid>, here: Grid) -> Vec<(String, Option<Grid>, Grid)> {
        vec![("t1".to_owned(), core, here)]
    }

    #[test]
    fn only_a_known_other_size_is_elsewhere() {
        assert!(elsewhere(Some((207, 57)), (287, 79)));
        assert!(!elsewhere(Some((287, 79)), (287, 79)));
        assert!(!elsewhere(None, (287, 79)));
        assert!(!elsewhere(Some((0, 57)), (287, 79)));
    }

    #[test]
    fn equal_sizes_have_no_note_and_no_wait() {
        let mut notes = SizeNotes::default();
        let now = Instant::now();
        assert_eq!(notes.look(pane(Some((80, 24)), (80, 24)), now), None);
        assert_eq!(notes.shown("t1", now + SHOW_AFTER * 2), None);
    }

    #[test]
    fn an_unknown_core_size_is_no_difference() {
        let mut notes = SizeNotes::default();
        let now = Instant::now();
        assert_eq!(notes.look(pane(None, (80, 24)), now), None);
        assert_eq!(notes.look(pane(Some((0, 0)), (80, 24)), now), None);
        assert_eq!(notes.shown("t1", now + SHOW_AFTER * 2), None);
    }

    #[test]
    fn a_difference_shows_only_after_it_has_lasted() {
        let mut notes = SizeNotes::default();
        let start = Instant::now();
        // First sight: the whole wait is still ahead.
        assert_eq!(
            notes.look(pane(Some((120, 40)), (80, 24)), start),
            Some(SHOW_AFTER)
        );
        assert_eq!(notes.shown("t1", start), None);
        // Part of it has passed: the rest is left, and the note is still away.
        let later = start + Duration::from_millis(1000);
        assert_eq!(
            notes.look(pane(Some((120, 40)), (80, 24)), later),
            Some(Duration::from_millis(500))
        );
        assert_eq!(notes.shown("t1", later), None);
        // Long enough: the note shows the core's size and nothing waits any more.
        let due = start + SHOW_AFTER;
        assert_eq!(notes.look(pane(Some((120, 40)), (80, 24)), due), None);
        assert_eq!(notes.shown("t1", due), Some((120, 40)));
    }

    #[test]
    fn a_change_of_either_size_starts_the_wait_again() {
        let mut notes = SizeNotes::default();
        let start = Instant::now();
        notes.look(pane(Some((120, 40)), (80, 24)), start);
        // The window was dragged: another grid, so the note must not show on the strength of the old difference.
        let later = start + SHOW_AFTER;
        assert_eq!(
            notes.look(pane(Some((120, 40)), (81, 24)), later),
            Some(SHOW_AFTER)
        );
        assert_eq!(notes.shown("t1", later), None);
    }

    #[test]
    fn agreement_ends_the_note_at_once() {
        let mut notes = SizeNotes::default();
        let start = Instant::now();
        notes.look(pane(Some((120, 40)), (80, 24)), start);
        let due = start + SHOW_AFTER;
        assert_eq!(notes.shown("t1", due), Some((120, 40)));
        // The person clicked: the core now reports this window's grid.
        assert_eq!(notes.look(pane(Some((80, 24)), (80, 24)), due), None);
        assert_eq!(notes.shown("t1", due), None);
    }

    #[test]
    fn forgetting_a_pane_hides_its_note_and_restarts_the_wait() {
        let mut notes = SizeNotes::default();
        let start = Instant::now();
        notes.look(pane(Some((120, 40)), (80, 24)), start);
        let due = start + SHOW_AFTER;
        assert_eq!(notes.shown("t1", due), Some((120, 40)));
        notes.forget("t1");
        assert_eq!(notes.shown("t1", due), None);
        // The core has not answered yet: the difference is timed from this moment, not from the old start.
        assert_eq!(
            notes.look(pane(Some((120, 40)), (80, 24)), due),
            Some(SHOW_AFTER)
        );
        assert_eq!(notes.shown("t1", due), None);
    }

    #[test]
    fn a_pane_that_is_not_on_show_is_forgotten() {
        let mut notes = SizeNotes::default();
        let start = Instant::now();
        notes.look(pane(Some((120, 40)), (80, 24)), start);
        notes.look(Vec::new(), start + Duration::from_secs(1));
        assert!(notes.seen.is_empty());
        // Back on show: the wait starts from the beginning.
        let back = start + Duration::from_secs(5);
        assert_eq!(
            notes.look(pane(Some((120, 40)), (80, 24)), back),
            Some(SHOW_AFTER)
        );
    }

    #[test]
    fn the_soonest_wait_of_several_panes_is_returned() {
        let mut notes = SizeNotes::default();
        let start = Instant::now();
        notes.look(pane(Some((120, 40)), (80, 24)), start);
        let later = start + Duration::from_millis(400);
        let panes = vec![
            ("t1".to_owned(), Some((120, 40)), (80, 24)),
            ("t2".to_owned(), Some((100, 30)), (80, 24)),
        ];
        // t1 has 1100 ms left, t2 has just started with 1500 ms.
        assert_eq!(notes.look(panes, later), Some(Duration::from_millis(1100)));
    }
}
