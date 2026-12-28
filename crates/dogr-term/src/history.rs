//! Reading far back: the rows a backend keeps on disk, shown in a terminal's scroll area (see `docs/design.md`, "How
//! the desktop should use the history").
//!
//! The window never holds all of a long history. It asks a [`HistorySource`] for one window of rows around the place
//! the person scrolled to, writes them as terminal text into a second screen state (the *reader*) of the same size as
//! the live one, and shows that instead of the live screen until the person scrolls back to the newest output. This
//! module is the plain data and the arithmetic of that; the view (`view.rs`) owns the two screen states and the tasks.
//! There is no GPUI here, so everything is tested without a window.
// TEST:history::tests (this file)

use crate::vt::{CellPosition, SearchLine, SearchProgress, Theme, Vt};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// How long to wait before asking again when the backend is still counting the rows of this width (its own advice is
/// 250 ms).
pub const BUILDING_RETRY: Duration = Duration::from_millis(250);

/// How many times a count is asked for while the backend says it is still counting, before the person is let go on
/// with the live screen (about eight seconds).
pub const BUILDING_TRIES: u32 = 32;

/// How long after a failure the next scroll does not try again.
pub const FAILURE_REST: Duration = Duration::from_secs(5);

/// How many matches one call of a search asks for (the backend gives 1000 at most). A page is a few round trips of
/// work for a long history, so the list grows while the person looks at it.
pub const SEARCH_PAGE: u32 = 200;

/// How many matches the list of a search keeps. A search that finds more stops here and counts as complete, so a word
/// that is in every line cannot make the window hold the whole history.
pub const MAX_HITS: usize = 10_000;

/// How long a new search waits before it asks the backend, so that a burst of typing sends only its last word.
pub const SEARCH_SETTLE: Duration = Duration::from_millis(150);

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
    /// The caller cancelled the call (a newer search took its place); nothing went wrong.
    Cancelled,
    /// The backend refused a copy because the text is over its limit (8 MB).
    TooBig,
}

/// A flag that tells a call on its way to stop. The view keeps one for each search it starts and sets it when the
/// search is replaced or closed; a source that can stop a backend's work watches it.
#[derive(Debug, Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    /// A flag that is not set.
    pub fn new() -> Cancel {
        Cancel::default()
    }

    /// Sets the flag. Every clone of it sees that.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    /// Whether the flag has been set.
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// A place in the text of a search: matches that start before it, or in an older line, are the ones still wanted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cursor {
    /// The line, as the backend numbers its lines.
    pub seq: u64,
    /// A byte of that line's text.
    pub byte_offset: u32,
}

/// One match of a search in the stored history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    /// The row the match starts on, counted from 0 at the oldest row of the whole history at the search's width (the
    /// numbering of [`Window::first`]).
    pub row: u64,
    /// The text around the match, ready to show.
    pub text: String,
}

/// What one call of a search brings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchPage {
    /// The matches, newest first.
    pub hits: Vec<Hit>,
    /// The search has reached the oldest line.
    pub done: bool,
    /// Where the next call goes on from; `None` when `done`.
    pub next: Option<Cursor>,
}

/// A row's place in the backend's numbering of lines: the line, and which wrapped row of it at the width the rows were
/// read at. Unlike a row's number it stays the same while older lines are evicted and newer ones arrive, so a selection
/// that is kept between two windows is kept by these.
// TEST:history::tests[a_selection_is_clipped_to_the_rows_of_a_window]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RowAnchor {
    /// The line's number, rising with every line the terminal ends.
    pub seq: u64,
    /// Which row of the line, from 0.
    pub sub_wrap: u32,
}

/// One end of a selection: a cell of a row.
// TEST:history::tests[a_selection_is_clipped_to_the_rows_of_a_window]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Spot {
    /// The row.
    pub anchor: RowAnchor,
    /// The column in that row.
    pub col: u16,
}

/// A selection in the stored history, kept in the backend's terms (anchors) so that it survives the replacement of the
/// window that was on show when it was made, and so that the backend can copy the text of the part the window does not
/// hold.
// TEST:history::tests[a_selection_is_clipped_to_the_rows_of_a_window, a_selection_inside_a_window_needs_no_backend]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HistorySelection {
    /// Where the selection began (not necessarily the earlier end: a drag upward starts below its end).
    pub start: Spot,
    /// Where the selection ends now.
    pub end: Spot,
}

impl HistorySelection {
    /// The two ends, the earlier one first.
    ///
    /// # Returns
    /// `(earlier, later)`.
    pub fn ordered(&self) -> (Spot, Spot) {
        if self.start <= self.end {
            (self.start, self.end)
        } else {
            (self.end, self.start)
        }
    }

    /// The part of the selection a window shows, in the window's own rows.
    ///
    /// # Parameters
    /// - `anchors`: the anchors of the window's rows, oldest first (one per row).
    /// - `cols`: the width of the screen (a selection that goes on below the window ends at the last column of the
    ///   window's last row).
    ///
    /// # Returns
    /// The first and the last cell of the part, with rows counted from the window's first row (the rows of the reader's
    /// screen state); `None` when the selection does not reach the window.
    // TEST:history::tests[a_selection_is_clipped_to_the_rows_of_a_window]
    pub fn within(&self, anchors: &[RowAnchor], cols: u16) -> Option<(CellPosition, CellPosition)> {
        let (from, to) = self.ordered();
        let (first, last) = (*anchors.first()?, *anchors.last()?);
        if to.anchor < first || from.anchor > last {
            return None;
        }
        let last_col = cols.saturating_sub(1);
        let start = if from.anchor < first {
            CellPosition { row: 0, col: 0 }
        } else {
            // The first row that is not before the anchor. A row that is not in the window although its place is (the
            // backend counts a `sub_wrap` past the last row of a line as that row) starts at the next row.
            let at = anchors.partition_point(|a| *a < from.anchor);
            let exact = anchors.get(at) == Some(&from.anchor);
            CellPosition {
                row: at as u32,
                col: if exact { from.col } else { 0 },
            }
        };
        let end = if to.anchor > last {
            CellPosition {
                row: (anchors.len() - 1) as u32,
                col: last_col,
            }
        } else {
            // The last row that is not after the anchor.
            let at = anchors.partition_point(|a| *a <= to.anchor) - 1;
            let exact = anchors[at] == to.anchor;
            CellPosition {
                row: at as u32,
                col: if exact { to.col } else { last_col },
            }
        };
        ((start.row, start.col) <= (end.row, end.col)).then_some((start, end))
    }

    /// Whether the whole selection is in the rows of a window, so that the window's own text is the selection's text.
    ///
    /// # Parameters
    /// - `anchors`: the anchors of the window's rows, oldest first.
    // TEST:history::tests[a_selection_inside_a_window_needs_no_backend]
    pub fn inside(&self, anchors: &[RowAnchor]) -> bool {
        let (from, to) = self.ordered();
        match (anchors.first(), anchors.last()) {
            (Some(first), Some(last)) => from.anchor >= *first && to.anchor <= *last,
            _ => false,
        }
    }
}

/// The cell of a row of a window, as a spot of a selection.
///
/// # Parameters
/// - `anchors`: the anchors of the window's rows, oldest first.
/// - `row`: the row, counted from the window's first row (a row past the last one counts as the last: a window shorter
///   than the screen is padded with empty rows).
/// - `col`: the column.
///
/// # Returns
/// The spot, or `None` for a window without rows.
// TEST:history::tests[a_selection_is_clipped_to_the_rows_of_a_window]
pub fn spot_at(anchors: &[RowAnchor], row: u32, col: u16) -> Option<Spot> {
    let index = (row as usize).min(anchors.len().checked_sub(1)?);
    Some(Spot {
        anchor: anchors[index],
        col,
    })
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
    /// The place of each row in the backend's numbering of lines, oldest first (as many as `count`).
    pub anchors: Vec<RowAnchor>,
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

    /// Whether this source can search the whole history (a backend may page it and not search it).
    fn can_search(&self) -> bool {
        false
    }

    /// Whether this source can read the text of a search as a regular expression ([`Query::regex`]). A source that
    /// cannot would look for the pattern's own characters, so the caller must not ask it to.
    // TEST:history_io::tests[a_search_reads_a_pattern_only_when_it_is_asked_to]
    fn can_regex_search(&self) -> bool {
        false
    }

    /// One page of a search over the whole history, newest match first.
    ///
    /// # Parameters
    /// - `query`: what to find.
    /// - `cols`: the width the rows of the hits are counted at.
    /// - `before`: where to go on from; `None` starts at the newest line.
    /// - `limit`: how many matches at most.
    /// - `cancel`: set when the answer is no longer wanted; a source that can, stops the work.
    ///
    /// # Returns
    /// The page, or why it could not be read ([`Failure::Cancelled`] when `cancel` stopped it).
    fn search(
        &self,
        query: Query<'_>,
        cols: u16,
        before: Option<Cursor>,
        limit: u32,
        cancel: &Cancel,
    ) -> Result<SearchPage, Failure> {
        let _ = (query, cols, before, limit, cancel);
        Err(Failure::Unavailable)
    }

    /// Whether this source can copy the text of a selection that goes beyond the shown window.
    fn can_copy(&self) -> bool {
        false
    }

    /// The text of a selection, read by the backend, so that it may reach rows the window does not hold.
    ///
    /// # Parameters
    /// - `cols`: the width the rows are counted at (the grid the view shows).
    /// - `selection`: the selection; the backend swaps its ends when they are the wrong way round.
    ///
    /// # Returns
    /// The text, or why it could not be read ([`Failure::TooBig`] when it is over the backend's limit).
    fn copy(&self, cols: u16, selection: &HistorySelection) -> Result<String, Failure> {
        let _ = (cols, selection);
        Err(Failure::Unavailable)
    }

    /// The oldest and the newest row of the whole history (for a selection of all of it).
    ///
    /// # Parameters
    /// - `cols`, `rows`: the grid the window shows.
    ///
    /// # Returns
    /// The anchors of the oldest and of the newest row, or why they could not be read.
    fn ends(&self, cols: u16, rows: u16) -> Result<(RowAnchor, RowAnchor), Failure> {
        let _ = (cols, rows);
        Err(Failure::Unavailable)
    }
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
        Failure::Cancelled => Outcome::Failed("the read was cancelled".to_owned()),
        Failure::TooBig => Outcome::Failed("the text was over the backend's limit".to_owned()),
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

/// The text of a selection that reaches beyond the shown window, read by the backend (waiting while it counts).
///
/// # Parameters
/// - `source`: where the rows come from.
/// - `cols`, `rows`: the screen's grid (the width the rows are counted at).
/// - `selection`: the selection; `None` takes the whole stored history, from its oldest row to its newest (the text of
///   a "select all").
///
/// # Returns
/// The text, or why it could not be read ([`Failure::TooBig`] when it is over the backend's limit).
// TEST:history::tests[a_selection_of_everything_is_asked_from_the_oldest_row_to_the_newest, the_text_of_a_selection_comes_from_the_source]
pub fn copy_text(
    source: &dyn HistorySource,
    cols: u16,
    rows: u16,
    selection: Option<HistorySelection>,
) -> Result<String, Failure> {
    let sleep: &dyn Fn(Duration) = &std::thread::sleep;
    let selection = match selection {
        Some(selection) => selection,
        None => {
            let (oldest, newest) = retrying(sleep, || source.ends(cols, rows))?;
            HistorySelection {
                start: Spot {
                    anchor: oldest,
                    col: 0,
                },
                end: Spot {
                    anchor: newest,
                    col: cols.saturating_sub(1),
                },
            }
        }
    };
    retrying(sleep, || source.copy(cols, &selection))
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
    enter_with(source, cols, rows, sleep, |total| {
        bottom_top(total, rows).saturating_sub(lines)
    })
}

/// The read that starts when the view must show a row far above the live screen at once (a match of a search): counts
/// the rows again (the number the caller knew may be old), and reads the window around the row.
///
/// # Parameters
/// - `source`: where the rows come from.
/// - `cols`, `rows`: the screen's grid.
/// - `top`: the first row of the screen wanted, a number of the whole history (put inside it).
/// - `sleep`: waits for the given time.
///
/// # Returns
/// [`Outcome::Entered`] (its `top` is the wanted row put inside the history), or why there is nothing to show.
// TEST:history::tests[a_row_far_above_the_live_screen_is_read_at_once]
pub fn enter_at(
    source: &dyn HistorySource,
    cols: u16,
    rows: u16,
    top: u64,
    sleep: &dyn Fn(Duration),
) -> Outcome {
    enter_with(source, cols, rows, sleep, |_| top)
}

/// The read of [`enter`] and [`enter_at`]: they differ only in where the screen starts.
///
/// # Parameters
/// - `source`: where the rows come from.
/// - `cols`, `rows`: the screen's grid.
/// - `sleep`: waits for the given time.
/// - `pick_top`: tells the first row wanted from the number of rows the history has now.
fn enter_with(
    source: &dyn HistorySource,
    cols: u16,
    rows: u16,
    sleep: &dyn Fn(Duration),
    pick_top: impl FnOnce(u64) -> u64,
) -> Outcome {
    let total = match retrying(sleep, || source.counts(cols, rows)) {
        Ok(total) => total,
        Err(failure) => return failed(failure),
    };
    // Everything the backend keeps is on the live screen: the screen's own scroll-back is all there is to show.
    if total <= u64::from(rows) {
        return Outcome::Nothing;
    }
    let top = clamp_top(pick_top(total), total, rows);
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

/// What a search looks for: the typed text and how it is read.
// TEST:history::tests[a_search_step_hands_the_way_of_reading_to_the_source]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Query<'a> {
    /// The typed text.
    pub text: &'a str,
    /// Read the text as a regular expression instead of looking for the text itself.
    pub regex: bool,
}

impl<'a> Query<'a> {
    /// A search for the text itself.
    ///
    /// # Parameters
    /// - `text`: the text to find.
    pub fn literal(text: &'a str) -> Self {
        Self { text, regex: false }
    }

    /// A search for a regular expression.
    ///
    /// # Parameters
    /// - `text`: the expression.
    pub fn pattern(text: &'a str) -> Self {
        Self { text, regex: true }
    }
}

/// How one call of a search ended, as the view takes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchOutcome {
    /// A page of matches.
    Page(SearchPage),
    /// The backend keeps no history to search: the live screen's own search is all there is.
    Unavailable,
    /// The call failed; the words are for the log, and the live screen's own search takes over.
    Failed(String),
    /// The search was replaced or closed while the call was on its way.
    Cancelled,
}

/// One call of a search. The first one counts the rows of this width first (waiting while the backend counts), because
/// the backend tells the row of a match only for a width it has counted.
///
/// # Parameters
/// - `source`: where the matches come from.
/// - `query`: what to find.
/// - `cols`, `rows`: the screen's grid.
/// - `before`: where to go on from; `None` for the first call.
/// - `cancel`: set when the answer is no longer wanted.
/// - `sleep`: waits for the given time.
///
/// # Returns
/// How the call ended.
// TEST:history::tests[a_search_counts_the_rows_before_its_first_page, a_search_that_was_cancelled_says_so, a_source_without_search_is_unavailable]
pub fn search_step(
    source: &dyn HistorySource,
    query: Query<'_>,
    cols: u16,
    rows: u16,
    before: Option<Cursor>,
    cancel: &Cancel,
    sleep: &dyn Fn(Duration),
) -> SearchOutcome {
    let outcome = |failure: Failure| match failure {
        Failure::Unavailable => SearchOutcome::Unavailable,
        Failure::Cancelled => SearchOutcome::Cancelled,
        Failure::Building => SearchOutcome::Failed("the rows were still being counted".to_owned()),
        Failure::Failed(why) => SearchOutcome::Failed(why),
        Failure::TooBig => {
            SearchOutcome::Failed("the text was over the backend's limit".to_owned())
        }
    };
    if cancel.is_cancelled() {
        return SearchOutcome::Cancelled;
    }
    if before.is_none()
        && let Err(failure) = retrying(sleep, || source.counts(cols, rows))
    {
        return outcome(failure);
    }
    match retrying(sleep, || {
        if cancel.is_cancelled() {
            return Err(Failure::Cancelled);
        }
        source.search(query, cols, before, SEARCH_PAGE, cancel)
    }) {
        Ok(page) => SearchOutcome::Page(page),
        Err(failure) => outcome(failure),
    }
}

/// Where a step in a newest-to-oldest list of matches goes (see [`Found::navigate`] for the rules).
///
/// # Parameters
/// - `total`: how many matches the list has.
/// - `selected`: the place that is selected now.
/// - `complete`: whether every match is in the list, so that it wraps round at its oldest end.
/// - `previous`: the direction (false = the next older match).
///
/// # Returns
/// The new place, or `None` when the selection stays as it is.
// TEST:history::tests[stepping_goes_round_the_list]
pub(crate) fn step(
    total: usize,
    selected: Option<usize>,
    complete: bool,
    previous: bool,
) -> Option<usize> {
    match (selected, previous) {
        _ if total == 0 => None,
        (None, _) => Some(0),
        (Some(at), false) if at + 1 < total => Some(at + 1),
        (Some(_), false) => complete.then_some(0),
        (Some(at), true) if at > 0 => Some(at - 1),
        (Some(_), true) => Some(total - 1),
    }
}

/// The matches of a search over the whole history, as the list of the find page reads them: newest first, the same
/// numbering as a search of the live screen (0 is the newest match). Plain data, so it is tested without a window.
#[derive(Debug, Clone, Default)]
pub struct Found {
    /// The matches read so far, newest first.
    hits: Vec<Hit>,
    /// Every page has come (the oldest line was reached, or the list is full).
    complete: bool,
    /// The match the person went to.
    selected: Option<usize>,
}

impl Found {
    /// A search that has found nothing yet.
    pub fn new() -> Found {
        Found::default()
    }

    /// Takes a page of matches.
    ///
    /// # Parameters
    /// - `page`: the page that came.
    ///
    /// # Returns
    /// Where to ask for the next page, or `None` when the search is complete.
    // TEST:history::tests[pages_make_one_list_newest_first, the_list_stops_at_its_limit]
    pub fn add(&mut self, page: SearchPage) -> Option<Cursor> {
        let room = MAX_HITS.saturating_sub(self.hits.len());
        let full = page.hits.len() >= room;
        self.hits.extend(page.hits.into_iter().take(room));
        if page.done || full || page.next.is_none() {
            self.complete = true;
            return None;
        }
        page.next
    }

    /// How far the search is, in the terms the find page reads.
    pub fn progress(&self) -> SearchProgress {
        SearchProgress {
            total: self.hits.len(),
            selected: self.selected,
            complete: self.complete,
        }
    }

    /// The row of the selected match, a number of the whole history.
    pub fn selected_row(&self) -> Option<u64> {
        self.selected
            .and_then(|i| self.hits.get(i))
            .map(|hit| hit.row)
    }

    /// A few matches from a place of the list, with the text around each.
    ///
    /// # Parameters
    /// - `from`: the first wanted place (0 is the newest match).
    /// - `count`: how many at most.
    // TEST:history::tests[pages_make_one_list_newest_first]
    pub fn lines(&self, from: usize, count: usize) -> Vec<SearchLine> {
        self.hits
            .iter()
            .enumerate()
            .skip(from)
            .take(count)
            .map(|(index, hit)| SearchLine {
                index,
                row: u32::try_from(hit.row).unwrap_or(u32::MAX),
                text: hit.text.clone(),
            })
            .collect()
    }

    /// Moves the selection to the next older match (`previous` false) or the next newer one (`previous` true). With
    /// nothing selected the first step picks the newest match. The list wraps round at its end once it is complete; a
    /// search that is still reading stays at the oldest match it has, because more of them are on their way.
    ///
    /// # Parameters
    /// - `previous`: the direction.
    ///
    /// # Returns
    /// Whether the selection moved.
    // TEST:history::tests[stepping_goes_round_the_list]
    pub fn navigate(&mut self, previous: bool) -> bool {
        let next = step(self.hits.len(), self.selected, self.complete, previous);
        self.selected = next.or(self.selected);
        next.is_some()
    }

    /// Selects the match at a place of the list.
    ///
    /// # Parameters
    /// - `index`: the place (0 is the newest match).
    ///
    /// # Returns
    /// Whether there is such a match.
    // TEST:history::tests[stepping_goes_round_the_list]
    pub fn select(&mut self, index: usize) -> bool {
        if index >= self.hits.len() {
            return false;
        }
        self.selected = Some(index);
        true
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
    /// The anchors of the rows of the shown window, oldest first (empty while the live screen is on show).
    pub anchors: Vec<RowAnchor>,
    /// The selection made on the reader, in the backend's terms; `Some` only while the reader is on show.
    pub selection: Option<HistorySelection>,
    /// Where the mouse button went down for the selection that is being made (a cell, not a word or a line), so that a
    /// drag can go on after the window was replaced.
    pub press: Option<Spot>,
    /// The selection gesture of the screen state on show began on this very screen state: it can go on by itself. A
    /// replaced reader has lost the gesture, and the view then moves the end of the selection itself.
    pub own_gesture: bool,
    /// "Select all" was done (on the live screen or on the reader) and nothing has changed the selection since: copying
    /// then takes the whole stored history from the backend, not only what the screen state holds.
    pub all_selected: bool,
    /// The "select all" above was made on the reader (so it ends with the reader), not on the live screen.
    pub all_on_reader: bool,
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
            anchors: Vec::new(),
            selection: None,
            press: None,
            own_gesture: false,
            all_selected: false,
            all_on_reader: false,
        }
    }

    /// Whether scrolling back goes through the history source (there is one, and it has not given up).
    pub fn usable(&self) -> bool {
        self.source.is_some() && !self.gave_up
    }

    /// Forgets the selection that was made on the reader (and the gesture that made it).
    pub fn forget_selection(&mut self) {
        self.selection = None;
        self.press = None;
        self.own_gesture = false;
        self.all_selected = false;
        self.all_on_reader = false;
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
            anchors: (first..first + count).map(line).collect(),
        }
    }

    /// The first row of line `seq`.
    fn line(seq: u64) -> RowAnchor {
        RowAnchor { seq, sub_wrap: 0 }
    }

    /// A cell of the first row of line `seq`.
    fn spot(seq: u64, col: u16) -> Spot {
        Spot {
            anchor: line(seq),
            col,
        }
    }

    /// A cell of a screen, as the reader's screen state counts them.
    fn cell(row: u32, col: u16) -> CellPosition {
        CellPosition { row, col }
    }

    #[test]
    fn a_selection_is_clipped_to_the_rows_of_a_window() {
        // A window of lines 10 to 19, 80 columns wide.
        let anchors: Vec<RowAnchor> = (10..20).map(line).collect();
        let within = |start: Spot, end: Spot| HistorySelection { start, end }.within(&anchors, 80);
        // Both ends in the window: the same cells, counted from the window's first row.
        assert_eq!(
            within(spot(12, 5), spot(14, 9)),
            Some((cell(2, 5), cell(4, 9)))
        );
        // A drag upward starts below its end: the earlier end still comes first.
        assert_eq!(
            within(spot(14, 9), spot(12, 5)),
            Some((cell(2, 5), cell(4, 9)))
        );
        // It began above the window: the window shows it from its first cell.
        assert_eq!(
            within(spot(3, 7), spot(12, 5)),
            Some((cell(0, 0), cell(2, 5)))
        );
        // It goes on below the window: the window shows it to its last cell.
        assert_eq!(
            within(spot(17, 7), spot(40, 5)),
            Some((cell(7, 7), cell(9, 79)))
        );
        // All of the window and more on both sides.
        assert_eq!(
            within(spot(1, 0), spot(90, 0)),
            Some((cell(0, 0), cell(9, 79)))
        );
        // Wholly above or below: nothing of it is in the window.
        assert_eq!(within(spot(1, 0), spot(9, 79)), None);
        assert_eq!(within(spot(20, 0), spot(30, 0)), None);
        // A window with no rows holds nothing.
        assert_eq!(
            HistorySelection {
                start: spot(1, 0),
                end: spot(2, 0)
            }
            .within(&[], 80),
            None
        );
    }

    #[test]
    fn a_selection_in_a_line_that_wraps_is_found_by_its_wrapped_row() {
        // Line 5 wraps into three rows at this width; line 6 is one row.
        let anchors = vec![
            RowAnchor {
                seq: 5,
                sub_wrap: 0,
            },
            RowAnchor {
                seq: 5,
                sub_wrap: 1,
            },
            RowAnchor {
                seq: 5,
                sub_wrap: 2,
            },
            line(6),
        ];
        let selection = HistorySelection {
            start: Spot {
                anchor: anchors[1],
                col: 3,
            },
            end: spot(6, 4),
        };
        assert_eq!(
            selection.within(&anchors, 40),
            Some((cell(1, 3), cell(3, 4)))
        );
        // A row the window does not have (the line is shorter at this width): the selection starts at the next row, and
        // ends at the end of the row before.
        let gap = HistorySelection {
            start: Spot {
                anchor: RowAnchor {
                    seq: 5,
                    sub_wrap: 9,
                },
                col: 3,
            },
            end: spot(6, 4),
        };
        assert_eq!(gap.within(&anchors, 40), Some((cell(3, 0), cell(3, 4))));
    }

    #[test]
    fn a_selection_inside_a_window_needs_no_backend() {
        let anchors: Vec<RowAnchor> = (10..20).map(line).collect();
        let inside = |start: Spot, end: Spot| HistorySelection { start, end }.inside(&anchors);
        assert!(inside(spot(10, 0), spot(19, 79)));
        assert!(inside(spot(15, 3), spot(12, 3)));
        assert!(!inside(spot(9, 0), spot(12, 0)));
        assert!(!inside(spot(12, 0), spot(20, 0)));
        assert!(
            !HistorySelection {
                start: spot(1, 0),
                end: spot(2, 0)
            }
            .inside(&[])
        );
    }

    #[test]
    fn a_cell_of_a_screen_row_is_a_spot_of_the_window() {
        let anchors: Vec<RowAnchor> = (10..13).map(line).collect();
        assert_eq!(spot_at(&anchors, 1, 7), Some(spot(11, 7)));
        // The screen is taller than the window: the rows past the last one count as the last.
        assert_eq!(spot_at(&anchors, 30, 7), Some(spot(12, 7)));
        assert_eq!(spot_at(&[], 0, 0), None);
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

    /// A source that copies: it remembers what it was asked and answers with text or a failure.
    struct Copier {
        asked: std::sync::Mutex<Vec<(u16, HistorySelection)>>,
        answer: Result<String, Failure>,
    }

    impl HistorySource for Copier {
        fn counts(&self, _: u16, _: u16) -> Result<u64, Failure> {
            Err(Failure::Unavailable)
        }

        fn window(&self, _: u16, _: u16, _: u64, _: u32) -> Result<Window, Failure> {
            Err(Failure::Unavailable)
        }

        fn can_copy(&self) -> bool {
            true
        }

        fn copy(&self, cols: u16, selection: &HistorySelection) -> Result<String, Failure> {
            self.asked.lock().unwrap().push((cols, *selection));
            self.answer.clone()
        }

        fn ends(&self, _: u16, _: u16) -> Result<(RowAnchor, RowAnchor), Failure> {
            Ok((line(4), line(9000)))
        }
    }

    fn copier(answer: Result<String, Failure>) -> Copier {
        Copier {
            asked: std::sync::Mutex::new(Vec::new()),
            answer,
        }
    }

    #[test]
    fn the_text_of_a_selection_comes_from_the_source() {
        let source = copier(Ok("some text".to_owned()));
        let selection = HistorySelection {
            start: spot(30, 4),
            end: spot(20, 9),
        };
        assert_eq!(
            copy_text(&source, 80, 24, Some(selection)).as_deref(),
            Ok("some text")
        );
        // The selection goes to the backend as it is (the backend swaps ends that are the wrong way round).
        assert_eq!(*source.asked.lock().unwrap(), vec![(80, selection)]);
        // A refusal because of the size, and any other failure, come back as they are.
        assert_eq!(
            copy_text(&copier(Err(Failure::TooBig)), 80, 24, Some(selection)),
            Err(Failure::TooBig)
        );
        assert_eq!(
            copy_text(&copier(Err(Failure::Unavailable)), 80, 24, Some(selection)),
            Err(Failure::Unavailable)
        );
    }

    #[test]
    fn a_selection_of_everything_is_asked_from_the_oldest_row_to_the_newest() {
        let source = copier(Ok("all".to_owned()));
        assert_eq!(copy_text(&source, 100, 24, None).as_deref(), Ok("all"));
        // From the first cell of the oldest row to the last cell of the newest.
        assert_eq!(
            *source.asked.lock().unwrap(),
            vec![(
                100,
                HistorySelection {
                    start: spot(4, 0),
                    end: spot(9000, 99)
                }
            )]
        );
        // A source that cannot say where its history ends cannot copy all of it.
        assert_eq!(
            copy_text(&fake(10, 0), 80, 24, None),
            Err(Failure::Unavailable)
        );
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

    #[test]
    fn a_row_far_above_the_live_screen_is_read_at_once() {
        let source = fake(1000, 0);
        let Outcome::Entered { window, top } = enter_at(&source, 80, 24, 100, &|_| {}) else {
            panic!();
        };
        // The window is centred on the middle of the screen that starts at the wanted row.
        assert_eq!(top, 100);
        assert_eq!(*source.asked.lock().unwrap(), vec![112]);
        assert!(Coverage::of(&window).serves(100, 24));
        // A row past the end is put inside the history, so the newest screen is shown.
        let Outcome::Entered { top, .. } = enter_at(&source, 80, 24, 5000, &|_| {}) else {
            panic!();
        };
        assert_eq!(top, 976);
    }

    /// A hit on a row.
    fn hit(row: u64) -> Hit {
        Hit {
            row,
            text: format!("line {row}"),
        }
    }

    /// A page of hits on the given rows, going on from `next` (done when there is none).
    fn page(rows: &[u64], next: Option<u64>) -> SearchPage {
        SearchPage {
            hits: rows.iter().map(|row| hit(*row)).collect(),
            done: next.is_none(),
            next: next.map(|seq| Cursor {
                seq,
                byte_offset: 0,
            }),
        }
    }

    /// A source that searches: it counts like [`Fake`] and gives its pages one after the other, noting what it was
    /// asked.
    struct Finder {
        counted: std::sync::atomic::AtomicU32,
        building: std::sync::atomic::AtomicU32,
        pages: std::sync::Mutex<Vec<SearchPage>>,
        asked: std::sync::Mutex<Vec<Option<Cursor>>>,
        /// The text and the way of reading of every call.
        queries: std::sync::Mutex<Vec<(String, bool)>>,
    }

    impl HistorySource for Finder {
        fn counts(&self, _: u16, _: u16) -> Result<u64, Failure> {
            use std::sync::atomic::Ordering;
            if self.building.load(Ordering::SeqCst) > 0 {
                self.building.fetch_sub(1, Ordering::SeqCst);
                return Err(Failure::Building);
            }
            self.counted.fetch_add(1, Ordering::SeqCst);
            Ok(1000)
        }

        fn window(&self, _: u16, _: u16, _: u64, _: u32) -> Result<Window, Failure> {
            Err(Failure::Unavailable)
        }

        fn can_search(&self) -> bool {
            true
        }

        fn can_regex_search(&self) -> bool {
            true
        }

        fn search(
            &self,
            query: Query<'_>,
            _: u16,
            before: Option<Cursor>,
            limit: u32,
            _: &Cancel,
        ) -> Result<SearchPage, Failure> {
            assert_eq!(limit, SEARCH_PAGE);
            self.queries
                .lock()
                .unwrap()
                .push((query.text.to_owned(), query.regex));
            self.asked.lock().unwrap().push(before);
            let mut pages = self.pages.lock().unwrap();
            if pages.is_empty() {
                return Err(Failure::Failed("no more pages".to_owned()));
            }
            Ok(pages.remove(0))
        }
    }

    fn finder(building: u32, pages: Vec<SearchPage>) -> Finder {
        Finder {
            counted: std::sync::atomic::AtomicU32::new(0),
            building: std::sync::atomic::AtomicU32::new(building),
            pages: std::sync::Mutex::new(pages),
            asked: std::sync::Mutex::new(Vec::new()),
            queries: std::sync::Mutex::new(Vec::new()),
        }
    }

    #[test]
    fn a_search_counts_the_rows_before_its_first_page() {
        use std::sync::atomic::Ordering;
        let source = finder(2, vec![page(&[900, 500], Some(7)), page(&[100], None)]);
        let slept = std::cell::Cell::new(0);
        let cancel = Cancel::new();
        let first = search_step(&source, Query::literal("x"), 80, 24, None, &cancel, &|_| {
            slept.set(slept.get() + 1)
        });
        // Two rounds of waiting for the count, then one count, then the page.
        assert_eq!(slept.get(), 2);
        assert_eq!(source.counted.load(Ordering::SeqCst), 1);
        let SearchOutcome::Page(first) = first else {
            panic!();
        };
        let cursor = first.next.expect("more to come");
        // The next page goes on from the cursor and does not count again.
        let second = search_step(
            &source,
            Query::literal("x"),
            80,
            24,
            Some(cursor),
            &cancel,
            &|_| {},
        );
        assert_eq!(source.counted.load(Ordering::SeqCst), 1);
        assert!(matches!(second, SearchOutcome::Page(p) if p.done));
        assert_eq!(*source.asked.lock().unwrap(), vec![None, Some(cursor)]);
    }

    #[test]
    fn a_search_that_was_cancelled_says_so() {
        let source = finder(0, vec![page(&[1], None)]);
        let cancel = Cancel::new();
        let other = cancel.clone();
        other.cancel();
        assert!(cancel.is_cancelled());
        let outcome = search_step(&source, Query::literal("x"), 80, 24, None, &cancel, &|_| {});
        assert_eq!(outcome, SearchOutcome::Cancelled);
        assert!(source.asked.lock().unwrap().is_empty());
    }

    #[test]
    fn a_source_without_search_is_unavailable() {
        let source = fake(1000, 0);
        assert!(!source.can_search());
        let outcome = search_step(
            &source,
            Query::literal("x"),
            80,
            24,
            None,
            &Cancel::new(),
            &|_| {},
        );
        assert_eq!(outcome, SearchOutcome::Unavailable);
        // A source that fails says why.
        let broken = finder(0, Vec::new());
        let outcome = search_step(
            &broken,
            Query::literal("x"),
            80,
            24,
            None,
            &Cancel::new(),
            &|_| {},
        );
        assert_eq!(outcome, SearchOutcome::Failed("no more pages".to_owned()));
    }

    /// The way the typed text is read goes through the step to the source unchanged, once for every page.
    #[test]
    fn a_search_step_hands_the_way_of_reading_to_the_source() {
        let source = finder(0, vec![page(&[900], Some(7)), page(&[100], None)]);
        let cancel = Cancel::new();
        let first = search_step(
            &source,
            Query::pattern("a.c"),
            80,
            24,
            None,
            &cancel,
            &|_| {},
        );
        let SearchOutcome::Page(first) = first else {
            panic!("a page was expected");
        };
        let cursor = first.next;
        let _ = search_step(
            &source,
            Query::literal("a.c"),
            80,
            24,
            cursor,
            &cancel,
            &|_| {},
        );
        assert_eq!(
            *source.queries.lock().unwrap(),
            vec![("a.c".to_owned(), true), ("a.c".to_owned(), false)]
        );
        assert!(source.can_regex_search());
        // A source that does not say it can read a pattern is not asked to by default.
        assert!(!fake(1000, 0).can_regex_search());
    }

    #[test]
    fn pages_make_one_list_newest_first() {
        let mut found = Found::new();
        assert!(found.progress().total == 0 && !found.progress().complete);
        let next = found.add(page(&[900, 500], Some(7)));
        assert_eq!(
            next,
            Some(Cursor {
                seq: 7,
                byte_offset: 0
            })
        );
        assert!(!found.progress().complete);
        assert_eq!(found.add(page(&[100], None)), None);
        let progress = found.progress();
        assert_eq!(
            (progress.total, progress.selected, progress.complete),
            (3, None, true)
        );
        let lines = found.lines(1, 5);
        assert_eq!(lines.len(), 2);
        assert_eq!(
            (lines[0].index, lines[0].row, lines[0].text.as_str()),
            (1, 500, "line 500")
        );
        assert_eq!(lines[1].index, 2);
        assert_eq!(found.selected_row(), None);
        assert!(found.select(2));
        assert_eq!(found.selected_row(), Some(100));
        assert!(!found.select(3));
    }

    #[test]
    fn the_list_stops_at_its_limit() {
        let mut found = Found::new();
        let rows: Vec<u64> = (0..MAX_HITS as u64 - 1).collect();
        assert!(found.add(page(&rows, Some(9))).is_some());
        // Two more would pass the limit: the list takes one and is complete, whatever the backend still has.
        assert_eq!(found.add(page(&[1, 2], Some(9))), None);
        let progress = found.progress();
        assert_eq!((progress.total, progress.complete), (MAX_HITS, true));
    }

    #[test]
    fn stepping_goes_round_the_list() {
        let mut found = Found::new();
        assert!(!found.navigate(false), "nothing to step to");
        found.add(page(&[30, 20, 10], Some(1)));
        // The first step picks the newest, the next ones go older; at the oldest a search that still reads stays.
        assert!(found.navigate(false));
        assert_eq!(found.progress().selected, Some(0));
        assert!(found.navigate(false) && found.navigate(false));
        assert_eq!(found.progress().selected, Some(2));
        assert!(!found.navigate(false), "more is on its way");
        // Newer goes back, and from the newest round to the oldest.
        assert!(found.navigate(true));
        assert_eq!(found.progress().selected, Some(1));
        assert!(found.select(0) && found.navigate(true));
        assert_eq!(found.progress().selected, Some(2));
        // A complete list wraps from the oldest to the newest.
        found.add(page(&[], None));
        assert!(found.navigate(false));
        assert_eq!(found.progress().selected, Some(0));
    }
}
