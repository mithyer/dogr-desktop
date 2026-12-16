//! Reading far back: the rows a backend keeps on disk, shown in a terminal's scroll area (see `docs/design.md`, "How
//! the desktop should use the history").
//!
//! The window never holds all of a long history. It asks a [`HistorySource`] for one window of rows around the place
//! the person scrolled to, writes them as terminal text into a second screen state (the *reader*) of the same size as
//! the live one, and shows that instead of the live screen until the person scrolls back to the newest output. This
//! module is the plain data and the arithmetic of that; the view (`view.rs`) owns the two screen states and the tasks.
//! There is no GPUI here, so everything is tested without a window.
// TEST:history::tests (this file)

use crate::vt::{Theme, Vt};
use std::sync::Arc;
use std::time::Duration;

/// How long to wait before asking again when the backend is still counting the rows of this width (its own advice is
/// 250 ms).
pub const BUILDING_RETRY: Duration = Duration::from_millis(250);

/// How many times a count is asked for while the backend says it is still counting, before the person is let go on
/// with the live screen (about eight seconds).
pub const BUILDING_TRIES: u32 = 32;

/// How long after a failure the next scroll does not try again.
pub const FAILURE_REST: Duration = Duration::from_secs(5);

/// Why a source could not give rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The backend is still counting the rows of this width; ask again soon.
    Building,
    /// The backend keeps no history for this terminal (history is off, or it cannot be read here): the live screen's
    /// own scroll-back is all there is.
    Unavailable,
    /// The call failed (the connection, a timeout); the words are for the log only.
    Failed(String),
}

/// One window of rows as terminal text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
    /// The number of the window's first row, from 0 at the oldest row of the whole history.
    pub first: u64,
    /// How many rows the window has.
    pub count: u64,
    /// The rows of the whole history at this width.
    pub total: u64,
    /// The rows as the text a terminal prints: styles, links, and a line feed between rows (none after a row that the
    /// width cut out of a longer line, so the screen state wraps it again).
    pub bytes: Vec<u8>,
    /// There are older rows than the window.
    pub more_before: bool,
    /// There are newer rows than the window.
    pub more_after: bool,
}

/// Where the rows come from. The app gives one per terminal whose backend can page its history; every call blocks
/// (the view calls them on the background executor), and none of them changes anything.
pub trait HistorySource: Send + Sync {
    /// How many rows the whole history has at this width.
    ///
    /// # Parameters
    /// - `cols`, `rows`: the grid the window shows (the backend counts at this width).
    ///
    /// # Returns
    /// The number of rows, or why they could not be counted ([`Failure::Building`] means ask again soon).
    fn counts(&self, cols: u16, rows: u16) -> Result<u64, Failure>;

    /// One window of rows around a row.
    ///
    /// # Parameters
    /// - `cols`, `rows`: the grid the window shows.
    /// - `centre`: the number of the row the window is centred on (a number past the end centres on the newest row).
    /// - `limit`: how many rows at most.
    ///
    /// # Returns
    /// The window, or why it could not be read.
    fn window(&self, cols: u16, rows: u16, centre: u64, limit: u32) -> Result<Window, Failure>;
}

/// How many rows one window holds for a screen of `rows` rows: a few screens, so that one fetch serves a while of
/// scrolling and the held rows stay few (the backend gives 512 at most).
///
/// # Parameters
/// - `rows`: the screen's height in rows.
///
/// # Returns
/// Four screens, but not fewer than 32 rows and not more than 512.
// TEST:history::tests[a_window_is_a_few_screens]
pub fn window_limit(rows: u16) -> u32 {
    (u32::from(rows) * 4).clamp(32, 512)
}

/// The highest first row a screen can have: the one that puts the newest row on the last line.
///
/// # Parameters
/// - `total`: the rows of the whole history.
/// - `rows`: the screen's height in rows.
// TEST:history::tests[the_top_is_kept_inside_the_history]
pub fn bottom_top(total: u64, rows: u16) -> u64 {
    total.saturating_sub(u64::from(rows))
}

/// Puts a wanted first row inside the history.
///
/// # Parameters
/// - `top`: the first row wanted.
/// - `total`: the rows of the whole history.
/// - `rows`: the screen's height in rows.
// TEST:history::tests[the_top_is_kept_inside_the_history]
pub fn clamp_top(top: u64, total: u64, rows: u16) -> u64 {
    top.min(bottom_top(total, rows))
}

/// What the shown window covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Coverage {
    /// The number of the window's first row.
    pub first: u64,
    /// How many rows the window has.
    pub count: u64,
    /// The rows of the whole history when the window was read.
    pub total: u64,
    /// There are older rows than the window.
    pub more_before: bool,
    /// There are newer rows than the window.
    pub more_after: bool,
}

impl Coverage {
    /// The coverage of a window.
    ///
    /// # Parameters
    /// - `window`: the window that was read.
    pub fn of(window: &Window) -> Coverage {
        Coverage {
            first: window.first,
            count: window.count,
            total: window.total,
            more_before: window.more_before,
            more_after: window.more_after,
        }
    }

    /// Puts a first row inside the window, so that the screen is full of its rows.
    ///
    /// # Parameters
    /// - `top`: the first row wanted.
    /// - `rows`: the screen's height in rows.
    // TEST:history::tests[the_top_is_kept_inside_the_window]
    pub fn clamp(&self, top: u64, rows: u16) -> u64 {
        let last = (self.first + self.count).saturating_sub(u64::from(rows));
        top.clamp(self.first, last.max(self.first))
    }

    /// Whether a screen that starts at `top` is served by this window with room to scroll on: the rows around it
    /// are in the window, or there are no more of them to read.
    ///
    /// # Parameters
    /// - `top`: the screen's first row.
    /// - `rows`: the screen's height in rows.
    // TEST:history::tests[a_screen_near_the_edge_of_the_window_wants_a_new_one]
    pub fn serves(&self, top: u64, rows: u16) -> bool {
        // Half a screen of room, but never more than a third of what the window has beyond one screen, so that a
        // window read around a row always serves that row (a very tall screen would otherwise ask again for ever).
        let margin = u64::from(rows / 2).min(self.count.saturating_sub(u64::from(rows)) / 3);
        let before = if self.more_before { margin } else { 0 };
        let after = if self.more_after { margin } else { 0 };
        top >= self.first + before && top + u64::from(rows) + after <= self.first + self.count
    }

    /// Whether the screen that starts at `top` shows the newest row of the history.
    ///
    /// # Parameters
    /// - `top`: the screen's first row.
    /// - `rows`: the screen's height in rows.
    // TEST:history::tests[the_newest_row_is_where_the_live_screen_takes_over]
    pub fn at_bottom(&self, top: u64, rows: u16) -> bool {
        !self.more_after && top + u64::from(rows) >= self.first + self.count
    }
}

/// The row a new window is centred on for a screen that starts at `top`.
///
/// # Parameters
/// - `top`: the screen's first row.
/// - `rows`: the screen's height in rows.
// TEST:history::tests[a_screen_near_the_edge_of_the_window_wants_a_new_one]
pub fn centre_for(top: u64, rows: u16) -> u64 {
    top + u64::from(rows / 2)
}

/// How a read ended, as the view takes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The person scrolled back from the live screen: the window, and the first row to show.
    Entered {
        /// The rows read.
        window: Window,
        /// The screen's first row, a number of the whole history.
        top: u64,
    },
    /// The person scrolled to the edge of the shown window (or dragged the scroll bar): the window around the new place.
    Moved {
        /// The rows read.
        window: Window,
    },
    /// There is nothing above the live screen: its own scroll-back is used, and the next try waits a little.
    Nothing,
    /// The backend keeps no history for this terminal: the live screen's own scroll-back is used from now on.
    Unavailable,
    /// The read failed; the words are for the log, and the next try waits a little.
    Failed(String),
}

/// Turns a failure into the outcome of the read that met it.
fn failed(failure: Failure) -> Outcome {
    match failure {
        Failure::Unavailable => Outcome::Unavailable,
        Failure::Building => Outcome::Failed("the rows were still being counted".to_owned()),
        Failure::Failed(why) => Outcome::Failed(why),
    }
}

/// Calls a read again while the backend says it is still counting.
///
/// # Parameters
/// - `sleep`: waits for the given time (the real one sleeps; a test counts).
/// - `call`: the read.
fn retrying<T>(
    sleep: &dyn Fn(Duration),
    mut call: impl FnMut() -> Result<T, Failure>,
) -> Result<T, Failure> {
    for _ in 0..BUILDING_TRIES {
        match call() {
            Err(Failure::Building) => sleep(BUILDING_RETRY),
            other => return other,
        }
    }
    Err(Failure::Building)
}

/// The read that starts when the person scrolls back from the live screen: counts the rows (waiting while the backend
/// counts), and reads the window `lines` rows above the live screen.
///
/// # Parameters
/// - `source`: where the rows come from.
/// - `cols`, `rows`: the screen's grid.
/// - `lines`: how many rows up the wheel has gone so far.
/// - `sleep`: waits for the given time.
///
/// # Returns
/// [`Outcome::Entered`], or why there is nothing to show.
// TEST:history::tests[scrolling_back_reads_the_window_above_the_live_screen, a_history_not_counted_yet_is_asked_again, a_history_that_fits_the_screen_is_nothing]
pub fn enter(
    source: &dyn HistorySource,
    cols: u16,
    rows: u16,
    lines: u64,
    sleep: &dyn Fn(Duration),
) -> Outcome {
    let total = match retrying(sleep, || source.counts(cols, rows)) {
        Ok(total) => total,
        Err(failure) => return failed(failure),
    };
    // Everything the backend keeps is on the live screen: the screen's own scroll-back is all there is to show.
    if total <= u64::from(rows) {
        return Outcome::Nothing;
    }
    let top = clamp_top(bottom_top(total, rows).saturating_sub(lines), total, rows);
    match retrying(sleep, || {
        source.window(cols, rows, centre_for(top, rows), window_limit(rows))
    }) {
        Ok(window) => Outcome::Entered { window, top },
        Err(failure) => failed(failure),
    }
}

/// The read that follows the person to the edge of the window: the window around a row.
///
/// # Parameters
/// - `source`: where the rows come from.
/// - `cols`, `rows`: the screen's grid.
/// - `centre`: the row the new window is centred on.
/// - `sleep`: waits for the given time.
///
/// # Returns
/// [`Outcome::Moved`], or why the window was not read.
// TEST:history::tests[a_window_is_read_around_the_row_asked_for]
pub fn reload(
    source: &dyn HistorySource,
    cols: u16,
    rows: u16,
    centre: u64,
    sleep: &dyn Fn(Duration),
) -> Outcome {
    match retrying(sleep, || {
        source.window(cols, rows, centre, window_limit(rows))
    }) {
        Ok(window) => Outcome::Moved { window },
        Err(failure) => failed(failure),
    }
}

/// Builds the reader: a second screen state with the rows of a window in its scroll area.
///
/// The text of the SGR and link codes is the app's work; this builds the reader from what it made.
///
/// # Parameters
/// - `cols`, `rows`: the live screen's grid (the reader has the same, so the rows are wrapped as the backend wrapped
///   them for this width).
/// - `theme`: the live screen's colours.
/// - `window`: the rows to show.
/// - `top`: the first row the screen should show, a number of the whole history (put inside the window).
///
/// # Returns
/// A screen state whose scroll area is the window, scrolled to `top`, with the cursor hidden.
// TEST:history::tests[the_reader_holds_the_window_and_shows_the_wanted_rows]
pub fn reader(cols: u16, rows: u16, theme: &Theme, window: &Window, top: u64) -> Vt {
    let mut vt = Vt::new(cols, rows);
    vt.set_theme(theme.clone());
    // The reader shows the past: no cursor.
    vt.write(b"\x1b[?25l");
    vt.write(&window.bytes);
    // A window shorter than the screen fills it with empty lines, so the rows start at the top.
    if window.count < u64::from(rows) {
        let pad = u64::from(rows) - window.count;
        vt.write("\r\n".repeat(pad as usize).as_bytes());
    }
    let top = Coverage::of(window).clamp(top, rows);
    vt.scroll_to_row(top.saturating_sub(window.first) as usize);
    vt
}

/// What the view keeps of the history reading (one per terminal view).
pub struct State {
    /// Which connection the source reads from (an address the app gives; a new one replaces the source).
    pub key: Option<usize>,
    /// Where the rows come from; none when the terminal's backend cannot page its history.
    pub source: Option<Arc<dyn HistorySource>>,
    /// The source said the history cannot be read here: the live screen's scroll-back is used instead until the key
    /// changes.
    pub gave_up: bool,
    /// What the shown window covers; `Some` exactly while the reader is on show instead of the live screen.
    pub shown: Option<Coverage>,
    /// A read is on its way.
    pub fetching: bool,
    /// Bumped whenever the reader is left or replaced, so an answer that was asked for before is not used.
    pub generation: u64,
    /// The first row the person asked for while a read was on its way (a drag of the scroll bar), a number of the whole
    /// history.
    pub want_top: Option<u64>,
    /// Rows the wheel went up while the first read was on its way; they are taken off the first row shown.
    pub pending_up: u64,
    /// The row the last window was centred on, so that a window which cannot serve its own centre is not asked for in
    /// a loop.
    pub last_centre: Option<u64>,
    /// After a failure the next scroll does not ask before this moment.
    pub rest_until: Option<std::time::Instant>,
}

impl State {
    /// A state with no source.
    pub fn new() -> State {
        State {
            key: None,
            source: None,
            gave_up: false,
            shown: None,
            fetching: false,
            generation: 0,
            want_top: None,
            pending_up: 0,
            last_centre: None,
            rest_until: None,
        }
    }

    /// Whether scrolling back goes through the history source (there is one, and it has not given up).
    pub fn usable(&self) -> bool {
        self.source.is_some() && !self.gave_up
    }
}

impl Default for State {
    fn default() -> Self {
        State::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vt::theme;

    /// A window of `count` rows named `row NNN`, from row `first`.
    fn window(first: u64, count: u64, total: u64) -> Window {
        let mut bytes = Vec::new();
        for n in first..first + count {
            if n > first {
                bytes.extend_from_slice(b"\r\n");
            }
            bytes.extend_from_slice(format!("row {n:03}").as_bytes());
        }
        Window {
            first,
            count,
            total,
            bytes,
            more_before: first > 0,
            more_after: first + count < total,
        }
    }

    /// The text of the first line the reader shows.
    fn top_text(vt: &mut Vt) -> String {
        let frame = vt.frame();
        frame.rows[0]
            .iter()
            .map(|cell| cell.text.as_str())
            .collect::<String>()
            .trim_end()
            .to_owned()
    }

    #[test]
    fn a_window_is_a_few_screens() {
        assert_eq!(window_limit(5), 32);
        assert_eq!(window_limit(24), 96);
        assert_eq!(window_limit(60), 240);
        assert_eq!(window_limit(500), 512);
    }

    #[test]
    fn the_top_is_kept_inside_the_history() {
        assert_eq!(bottom_top(100, 24), 76);
        assert_eq!(bottom_top(10, 24), 0);
        assert_eq!(clamp_top(500, 100, 24), 76);
        assert_eq!(clamp_top(40, 100, 24), 40);
    }

    #[test]
    fn the_top_is_kept_inside_the_window() {
        let cover = Coverage::of(&window(100, 96, 1000));
        assert_eq!(cover.clamp(0, 24), 100);
        assert_eq!(cover.clamp(150, 24), 150);
        assert_eq!(cover.clamp(900, 24), 172);
    }

    #[test]
    fn a_screen_near_the_edge_of_the_window_wants_a_new_one() {
        let cover = Coverage::of(&window(100, 96, 1000));
        assert!(cover.serves(140, 24));
        // Less than half a screen from the older edge, and there are older rows.
        assert!(!cover.serves(105, 24));
        // Less than half a screen from the newer edge, and there are newer rows.
        assert!(!cover.serves(170, 24));
        assert_eq!(centre_for(105, 24), 117);
        // The oldest rows have no older neighbours, so the edge is the end.
        let oldest = Coverage::of(&window(0, 96, 1000));
        assert!(oldest.serves(0, 24));
    }

    #[test]
    fn the_newest_row_is_where_the_live_screen_takes_over() {
        let end = Coverage::of(&window(904, 96, 1000));
        assert!(end.at_bottom(976, 24));
        assert!(!end.at_bottom(975, 24));
        let middle = Coverage::of(&window(100, 96, 1000));
        assert!(!middle.at_bottom(172, 24));
    }

    #[test]
    fn the_reader_holds_the_window_and_shows_the_wanted_rows() {
        let win = window(100, 96, 1000);
        let mut vt = reader(20, 24, &theme(), &win, 130);
        assert_eq!(vt.scrollbar().total, 96);
        assert_eq!(vt.scrollbar().len, 24);
        assert_eq!(vt.scrollbar().offset, 30);
        assert_eq!(top_text(&mut vt), "row 130");
        // A top outside the window is put inside it.
        let mut vt = reader(20, 24, &theme(), &win, 5);
        assert_eq!(top_text(&mut vt), "row 100");
    }

    /// A source with a fixed history of `total` rows that answers `counts` with `building` failures first.
    struct Fake {
        total: u64,
        building: std::sync::atomic::AtomicU32,
        unavailable: bool,
        asked: std::sync::Mutex<Vec<u64>>,
    }

    impl HistorySource for Fake {
        fn counts(&self, _: u16, _: u16) -> Result<u64, Failure> {
            use std::sync::atomic::Ordering;
            if self.unavailable {
                return Err(Failure::Unavailable);
            }
            if self.building.load(Ordering::SeqCst) > 0 {
                self.building.fetch_sub(1, Ordering::SeqCst);
                return Err(Failure::Building);
            }
            Ok(self.total)
        }

        fn window(&self, _: u16, _: u16, centre: u64, limit: u32) -> Result<Window, Failure> {
            self.asked.lock().unwrap().push(centre);
            let first = centre.saturating_sub(u64::from(limit) / 2);
            let count = u64::from(limit).min(self.total - first);
            Ok(window(first, count, self.total))
        }
    }

    fn fake(total: u64, building: u32) -> Fake {
        Fake {
            total,
            building: std::sync::atomic::AtomicU32::new(building),
            unavailable: false,
            asked: std::sync::Mutex::new(Vec::new()),
        }
    }

    #[test]
    fn scrolling_back_reads_the_window_above_the_live_screen() {
        let source = fake(1000, 0);
        let outcome = enter(&source, 80, 24, 3, &|_| {});
        // The live screen is rows 976..1000: three rows up is 973, and the window is centred on its middle.
        let Outcome::Entered { window, top } = outcome else {
            panic!("{outcome:?}");
        };
        assert_eq!(top, 973);
        assert_eq!(*source.asked.lock().unwrap(), vec![985]);
        assert!(Coverage::of(&window).serves(top, 24));
    }

    #[test]
    fn a_history_not_counted_yet_is_asked_again() {
        let source = fake(1000, 3);
        let waited = std::cell::Cell::new(0);
        let outcome = enter(&source, 80, 24, 1, &|time| {
            assert_eq!(time, BUILDING_RETRY);
            waited.set(waited.get() + 1);
        });
        assert!(matches!(outcome, Outcome::Entered { .. }));
        assert_eq!(waited.get(), 3);
        // A count that never finishes ends as a failure, not a hang.
        let stuck = fake(1000, u32::MAX);
        let outcome = enter(&stuck, 80, 24, 1, &|_| {});
        assert!(matches!(outcome, Outcome::Failed(_)));
    }

    #[test]
    fn a_history_that_fits_the_screen_is_nothing() {
        assert_eq!(enter(&fake(24, 0), 80, 24, 1, &|_| {}), Outcome::Nothing);
        let mut gone = fake(1000, 0);
        gone.unavailable = true;
        assert_eq!(enter(&gone, 80, 24, 1, &|_| {}), Outcome::Unavailable);
    }

    #[test]
    fn a_window_is_read_around_the_row_asked_for() {
        let source = fake(1000, 0);
        let Outcome::Moved { window } = reload(&source, 80, 24, 500, &|_| {}) else {
            panic!();
        };
        assert_eq!(window.first, 452);
        assert!(Coverage::of(&window).serves(488, 24));
    }

    #[test]
    fn a_tall_screen_is_served_by_a_window_around_its_row() {
        // 300 rows of screen, 512 rows of window: the margin shrinks so the centre row is still served.
        let cover = Coverage::of(&window(100, 512, 5000));
        let top = 100 + (512 - 300) / 2;
        assert!(cover.serves(top, 300));
    }

    #[test]
    fn a_short_window_starts_at_the_top_of_the_screen() {
        let win = window(0, 5, 5);
        let mut vt = reader(20, 24, &theme(), &win, 0);
        assert_eq!(top_text(&mut vt), "row 000");
    }
}
