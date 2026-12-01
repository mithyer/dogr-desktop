//! What a terminal does between "the program was told its new size" and "the program has redrawn for it".
//!
//! While the window is dragged the screen keeps the arrangement it has (a wider window shows blank space at the
//! right, a narrower one cuts the text off); once the size has rested the program is told, and the screen keeps the
//! old picture, under a waiting mark, until the program's redraw is in. Then the new arrangement replaces it at
//! once. This module is the timing of that last part, as plain data: [`Settle`] says when the old picture may go
//! and which of the mark's three blocks is lit. The view (`view.rs`) owns the picture and draws the mark.
//!
//! The mark and its times follow the iOS app (`LoadingCenter`, `Timing.standard`: the mark shows after 200 ms so
//! quick work never flashes it; `CursorBlocksMark`: three blocks like a terminal cursor, lit one after the other,
//! 0.22 s each). One difference: iOS keeps the mark 500 ms once it shows; here the old picture goes with the mark,
//! so the hold is shorter.

use std::time::{Duration, Instant};

/// How long after the program was told the new size the mark shows (iOS: `showAfter`). A redraw that is in sooner
/// never shows it.
pub const MARK_AFTER: Duration = Duration::from_millis(200);
/// How long the mark stays once it has shown, so it does not flash (iOS: `holdFor`, 500 ms).
pub const MARK_HOLD: Duration = Duration::from_millis(300);
/// How long the program's output must rest before its redraw counts as complete.
pub const QUIET: Duration = Duration::from_millis(100);
/// How many bytes make a write part of a redraw. A spinner frame, a clock or a cursor move is far smaller; a screen's
/// worth of text is far larger. Once a redraw-sized write has come in, the small ones no longer move the end, so a
/// program that animates a spinner does not keep the old picture on screen until the limit.
pub const BIG: usize = 256;
/// How long to wait for the first write of a program that is not known to ignore size changes. A program that
/// redraws a long history (Pi, a TUI over a slow link) thinks for a while before its first byte; showing the screen's
/// own re-arrangement (the old text re-wrapped) in that gap is the flicker the wait exists to hide, so the old
/// picture stays, with the mark from [`MARK_AFTER`] on. A program that answers sooner ends the wait sooner.
pub const FIRST_REPLY: Duration = Duration::from_millis(800);
/// How long to wait for the first write of a program that did not answer the last size it was told: one that
/// ignores the size change (`cat`, `sleep`) never redraws, so the screen's own re-arrangement is what there is to
/// show. It is the same as [`MARK_AFTER`], so such a program never shows the mark either.
pub const NO_REPLY: Duration = Duration::from_millis(200);
/// The longest the old picture stays after the program was told the size, however it keeps writing (a build log,
/// a redraw of many megabytes): then the live screen shows, as it did before this wait existed.
pub const LIMIT: Duration = Duration::from_millis(1000);
/// How long each of the mark's three blocks stays lit (iOS: `CursorBlocksMark.step`).
pub const BLOCK_STEP: Duration = Duration::from_millis(220);
/// How often the waiting task looks at the clock at most (the lit block changes at most every [`BLOCK_STEP`]).
pub const TICK: Duration = Duration::from_millis(40);
/// How much of the screen's page colour covers the old picture under the mark (iOS: the canvas at 0.78).
pub const VEIL: f32 = 0.78;

/// How long to wait for a program's first write after a size, given what it did the last time.
///
/// # Parameters
/// - `answered_last`: whether the program wrote something during the previous wait (`None` before there was one).
///
/// # Returns
/// [`NO_REPLY`] for a program that ignored the last size, [`FIRST_REPLY`] otherwise (answered, or not known yet).
// TEST:settle::tests[the_patience_follows_what_the_program_did_last_time]
pub fn patience(answered_last: Option<bool>) -> Duration {
    if answered_last == Some(false) {
        NO_REPLY
    } else {
        FIRST_REPLY
    }
}

/// The answer of [`Settle::step`].
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// The old picture stays: look again after this long at the latest.
    Wait(Duration),
    /// The redraw is complete (or the wait is over): show the live screen.
    Reveal,
}

/// One wait for a program's redraw, from the moment it was told the size.
// TEST:settle::tests
#[derive(Debug)]
pub struct Settle {
    /// When the program was told the size.
    since: Instant,
    /// How long to wait for the program's first write (see [`patience`]).
    patience: Duration,
    /// When the program last wrote a redraw-sized chunk (at least [`BIG`] bytes) since then.
    last_big: Option<Instant>,
    /// When the program last wrote anything since then (`None` while it has written nothing).
    last_any: Option<Instant>,
    /// The mark as the last tick saw it, to tell whether the screen needs another frame.
    seen: Option<usize>,
}

impl Settle {
    /// Starts a wait.
    ///
    /// # Parameters
    /// - `now`: the moment the program was told the size.
    /// - `patience`: how long to wait for its first write if it writes nothing (see [`patience`]).
    pub fn new(now: Instant, patience: Duration) -> Self {
        Self {
            since: now,
            patience,
            last_big: None,
            last_any: None,
            seen: None,
        }
    }

    /// The program wrote something: its redraw is on the way, and the wait restarts its rest.
    ///
    /// # Parameters
    /// - `now`: the time of the output.
    /// - `bytes`: how much it wrote (a chunk of [`BIG`] bytes or more is a redraw; smaller ones are noted but do not
    ///   move the end once a redraw has come in).
    pub fn wrote(&mut self, now: Instant, bytes: usize) {
        self.last_any = Some(now);
        if bytes >= BIG {
            self.last_big = Some(now);
        }
    }

    /// Whether the program wrote anything since it was told the size (what [`patience`] is asked with next time).
    pub fn answered(&self) -> bool {
        self.last_any.is_some()
    }

    /// When the old picture may go, as things stand (more output moves it later).
    ///
    /// The redraw is complete when the program has rested for [`QUIET`] after its last redraw-sized write (or, when it
    /// only wrote small things, after the last of them; or, when it wrote nothing, after [`NO_REPLY`]), and never
    /// later than [`LIMIT`] after the start. If the mark shows by then, it stays for [`MARK_HOLD`] before it goes.
    fn reveal_at(&self) -> Instant {
        let limit = self.since + LIMIT;
        let ready = match (self.last_big, self.last_any) {
            (Some(at), _) | (None, Some(at)) => (at + QUIET).min(limit),
            (None, None) => (self.since + self.patience).min(limit),
        };
        let mark_up = self.since + MARK_AFTER;
        if ready > mark_up {
            ready.max(mark_up + MARK_HOLD)
        } else {
            ready
        }
    }

    /// Asks what to do now.
    ///
    /// # Parameters
    /// - `now`: the time of asking.
    ///
    /// # Returns
    /// [`Step::Reveal`] when the old picture may go; otherwise how long to wait before asking again.
    pub fn step(&self, now: Instant) -> Step {
        let at = self.reveal_at();
        if now >= at {
            Step::Reveal
        } else {
            Step::Wait((at - now).min(TICK))
        }
    }

    /// Which of the mark's three blocks is lit.
    ///
    /// # Parameters
    /// - `now`: the time to ask about.
    ///
    /// # Returns
    /// The lit block (0, 1 or 2), or `None` while the mark does not show yet.
    pub fn mark(&self, now: Instant) -> Option<usize> {
        let up = self.since + MARK_AFTER;
        let shown = now.checked_duration_since(up)?;
        Some((shown.as_millis() / BLOCK_STEP.as_millis()) as usize % 3)
    }

    /// Whether the mark looks different now from when this was last asked (it appeared, or the next block lit), which
    /// is when the screen needs a new frame.
    ///
    /// # Parameters
    /// - `now`: the time of asking.
    pub fn mark_changed(&mut self, now: Instant) -> bool {
        let mark = self.mark(now);
        std::mem::replace(&mut self.seen, mark) != mark
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The offset of a moment from the start.
    fn after(t0: Instant, millis: u64) -> Instant {
        t0 + Duration::from_millis(millis)
    }

    /// A program that redraws at once and rests is waited for until its rest, and the mark never shows.
    #[test]
    fn a_quick_redraw_ends_before_the_mark_shows() {
        let t0 = Instant::now();
        let mut settle = Settle::new(t0, FIRST_REPLY);
        settle.wrote(after(t0, 30), 4000);
        assert_eq!(settle.reveal_at(), after(t0, 130));
        assert_eq!(
            settle.step(after(t0, 129)),
            Step::Wait(Duration::from_millis(1))
        );
        assert_eq!(settle.step(after(t0, 130)), Step::Reveal);
        assert_eq!(settle.mark(after(t0, 129)), None);
    }

    /// A program that ignored the last size is not waited for longer than the mark's delay, so it never shows the
    /// mark.
    #[test]
    fn a_program_that_does_not_answer_is_not_waited_for() {
        let t0 = Instant::now();
        let settle = Settle::new(t0, patience(Some(false)));
        assert_eq!(settle.reveal_at(), after(t0, 200));
        assert_eq!(settle.step(after(t0, 200)), Step::Reveal);
        assert_eq!(settle.mark(after(t0, 199)), None);
    }

    /// A program that thinks for a while before its redraw (Pi on a long history) is waited for: the old picture
    /// stays and the mark shows meanwhile, instead of the re-wrapped old text being on show in that gap.
    #[test]
    fn a_slow_first_reply_is_waited_for_under_the_mark() {
        let t0 = Instant::now();
        let mut settle = Settle::new(t0, patience(None));
        // Nothing yet at 350 ms: still waiting, and the mark shows.
        assert_eq!(settle.step(after(t0, 350)), Step::Wait(TICK));
        assert_eq!(settle.mark(after(t0, 350)), Some(0));
        assert!(!settle.answered());
        settle.wrote(after(t0, 350), 4000);
        assert!(settle.answered());
        // The rest ends at 450 ms; the mark has been up since 200 ms and stays until 500 ms.
        assert_eq!(settle.reveal_at(), after(t0, 500));
        // A program that never writes is let go at the end of its patience.
        let silent = Settle::new(t0, patience(None));
        assert_eq!(silent.reveal_at(), after(t0, 800));
    }

    /// What the program did last time decides how long the first write is waited for.
    #[test]
    fn the_patience_follows_what_the_program_did_last_time() {
        assert_eq!(patience(None), FIRST_REPLY);
        assert_eq!(patience(Some(true)), FIRST_REPLY);
        assert_eq!(patience(Some(false)), NO_REPLY);
    }

    /// A redraw that is still coming in when the mark's delay is over shows the mark, which then stays for its hold
    /// even if the redraw ends sooner.
    #[test]
    fn a_mark_that_showed_stays_for_its_hold() {
        let t0 = Instant::now();
        let mut settle = Settle::new(t0, FIRST_REPLY);
        settle.wrote(after(t0, 190), 4000);
        // The rest would end at 290 ms; the mark came up at 200 ms and stays until 500 ms.
        assert_eq!(settle.reveal_at(), after(t0, 500));
        assert_eq!(settle.mark(after(t0, 250)), Some(0));
        assert_eq!(
            settle.step(after(t0, 499)),
            Step::Wait(Duration::from_millis(1))
        );
        assert_eq!(settle.step(after(t0, 500)), Step::Reveal);
    }

    /// More output moves the end later, up to the limit; a program that never rests gets the limit.
    #[test]
    fn a_program_that_never_rests_is_waited_for_up_to_the_limit() {
        let t0 = Instant::now();
        let mut settle = Settle::new(t0, FIRST_REPLY);
        for ms in (0..=950).step_by(50) {
            settle.wrote(after(t0, ms), 4000);
        }
        assert_eq!(settle.reveal_at(), after(t0, 1000));
        assert_eq!(
            settle.step(after(t0, 999)),
            Step::Wait(Duration::from_millis(1))
        );
        assert_eq!(settle.step(after(t0, 1000)), Step::Reveal);
    }

    /// A tick never waits longer than [`TICK`], so the mark's blocks and the end are noticed in time.
    #[test]
    fn a_wait_is_cut_into_ticks() {
        let t0 = Instant::now();
        let mut settle = Settle::new(t0, FIRST_REPLY);
        settle.wrote(after(t0, 190), 4000);
        assert_eq!(settle.step(after(t0, 190)), Step::Wait(TICK));
    }

    /// A spinner that ticks every 80 ms does not hold the old picture once the redraw has rested.
    #[test]
    fn small_writes_after_a_redraw_do_not_move_the_end() {
        let t0 = Instant::now();
        let mut settle = Settle::new(t0, FIRST_REPLY);
        settle.wrote(after(t0, 20), 6000);
        for ms in (100..=900).step_by(80) {
            settle.wrote(after(t0, ms), 30);
        }
        assert_eq!(settle.reveal_at(), after(t0, 120));
    }

    /// A program that only writes small things (a shell redrawing its prompt) is waited for until they rest, and
    /// one that never stops writing small things until the limit.
    #[test]
    fn only_small_writes_count_as_the_redraw_when_nothing_bigger_comes() {
        let t0 = Instant::now();
        let mut settle = Settle::new(t0, FIRST_REPLY);
        settle.wrote(after(t0, 20), 90);
        assert_eq!(settle.reveal_at(), after(t0, 120));
        for ms in (100..=900).step_by(80) {
            settle.wrote(after(t0, ms), 30);
        }
        assert_eq!(settle.reveal_at(), after(t0, 1000));
    }

    /// The three blocks are lit in turn, a step each, from the moment the mark shows.
    #[test]
    fn the_blocks_are_lit_one_after_the_other() {
        let t0 = Instant::now();
        let settle = Settle::new(t0, FIRST_REPLY);
        let up = MARK_AFTER.as_millis() as u64;
        let step = BLOCK_STEP.as_millis() as u64;
        assert_eq!(settle.mark(after(t0, up - 1)), None);
        assert_eq!(settle.mark(after(t0, up)), Some(0));
        assert_eq!(settle.mark(after(t0, up + step - 1)), Some(0));
        assert_eq!(settle.mark(after(t0, up + step)), Some(1));
        assert_eq!(settle.mark(after(t0, up + 2 * step)), Some(2));
        assert_eq!(settle.mark(after(t0, up + 3 * step)), Some(0));
    }

    /// The screen needs a frame when the mark appears and when the next block lights, not in between.
    #[test]
    fn a_frame_is_asked_for_only_when_the_mark_changes() {
        let t0 = Instant::now();
        let mut settle = Settle::new(t0, FIRST_REPLY);
        assert!(!settle.mark_changed(after(t0, 100)));
        assert!(settle.mark_changed(after(t0, 200)));
        assert!(!settle.mark_changed(after(t0, 300)));
        assert!(settle.mark_changed(after(t0, 420)));
    }
}
