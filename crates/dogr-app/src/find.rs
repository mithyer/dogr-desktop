//! What the find page of the search panel says about a terminal's search.
//!
//! The search itself runs in the terminal view (`dogr_term::view::TerminalView::find_set` and the others, on
//! libghostty's search, or on the backend's search of the whole history, which can also read a regular expression);
//! the find page shows one short line about it: nothing typed yet, still counting, no match, which match of how many.
//! Under the field it lists the matches with the line each is on, as many as fit, scrolled by the wheel or by a bar.
//! This module holds those decisions as plain data with no window, so the words and the choices can be tested.
use dogr_term::view::FindProblem;
use dogr_term::vt::{SearchLine, SearchProgress};
use regex::Regex;
use std::ops::Range;
use std::time::Duration;

/// How long the find page waits after the last key of a plain search before it searches, so that a burst of typing
/// searches only its last word. A regular expression does not wait for a rest at all: it is searched when the person
/// confirms it (see [`Hold::Enter`]).
pub const TYPING_REST: Duration = Duration::from_millis(500);

/// The most matches the list of the find page shows at once. A short window shows fewer (see [`rows_that_fit`]).
pub const LIST_ROWS: usize = 20;

/// The share of the window's height the panel with its list may take at most, so that the terminal below it keeps
/// room to show the match that was gone to.
const MAX_SHARE: f32 = 0.75;

/// The least length of the scroll bar's thumb, as a share of the bar (a long list would make it too thin to grab).
const MIN_THUMB: f32 = 0.08;

/// How many characters of a line stay in front of its first match when the line is cut at the front.
const LEAD: usize = 24;

/// The mark that stands for the part of a line that was cut off at the front.
const CUT: &str = "\u{2026}";

/// The line the find page shows at the right of its text field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FindLabel {
    /// Nothing is typed, so there is nothing to say.
    Empty,
    /// The search has not finished; the number is how many matches are known so far (0 = none yet).
    Searching(usize),
    /// The search finished and found nothing.
    NoMatch,
    /// The search finished and one match is selected: its place (counted from 1, newest first) and the total.
    Of(usize, usize),
    /// The search finished, there are matches and none is selected yet: the total.
    Matches(usize),
    /// The text is read as a regular expression and is not one.
    BadPattern,
    /// The search of a regular expression could not be done (the backend refused it or failed to read).
    Failed,
    /// The text is a regular expression that has not been searched yet: Enter (or the button) searches it.
    Confirm,
}

/// What the text in the field has been told to search: the words and whether they were read as a regular expression.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sent {
    /// The words the terminal was asked to search.
    pub words: String,
    /// Whether they were read as a regular expression.
    pub regex: bool,
}

/// What the words in the field wait for before they are searched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hold {
    /// Nothing: the field is empty, or its words (read the same way) are the ones that were searched.
    None,
    /// Plain words that wait for the typing rest ([`TYPING_REST`]).
    Rest,
    /// A regular expression that waits for the person to confirm it (Enter or the button).
    Enter,
}

/// Works out what the field's words wait for.
///
/// # Parameters
/// - `sent`: what the terminal was last asked to search, or `None` when no search is on.
/// - `words`: the words in the field now.
/// - `regex`: whether the words are read as a regular expression now.
///
/// # Returns
/// [`Hold::None`] when there is nothing to search or the search already has these words read this way, else
/// [`Hold::Enter`] for a pattern and [`Hold::Rest`] for plain words.
// TEST:find::tests[a_pattern_waits_for_enter_and_plain_words_for_the_rest]
pub fn hold(sent: Option<&Sent>, words: &str, regex: bool) -> Hold {
    if words.is_empty() || sent.is_some_and(|sent| sent.words == words && sent.regex == regex) {
        Hold::None
    } else if regex {
        Hold::Enter
    } else {
        Hold::Rest
    }
}

/// What the find page must adjust when the pane's ability to search by regular expression changes while the page is
/// open (for example, when a full-screen program enters or leaves the alternate screen).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModeSync {
    /// Nothing to adjust: the sent search and the current reading mode agree.
    Keep,
    /// The pane lost regular-expression search while a pattern was active: the terminal view fell back to searching as
    /// plain text, so the panel marks its sent state as plain text and starts a typing-rest wait if the field holds
    /// different words.
    Downgraded {
        /// Whether the field holds unsent edits that now need a plain-text typing-rest timer.
        wait: bool,
    },
    /// The pane lost regular-expression search while typed words were waiting for Enter (nothing searched yet): start
    /// the plain-text typing-rest wait so the label never stays stuck on "Searching...".
    WaitPlain,
    /// The pane regained regular-expression search while plain text was active: clear the plain matches and wait for
    /// Enter, matching what switching the pattern toggle on does.
    ClearForPattern,
}

/// Works out how to reconcile the find panel's sent state when the pane's regular-expression availability changes.
///
/// # Parameters
/// - `sent`: what the terminal was last asked to search, or `None` when no search is on.
/// - `words`: the words in the field now.
/// - `regex`: whether the words are read as a regular expression now.
/// - `waiting`: whether a plain-text typing-rest timer is already running.
///
/// # Returns
/// The adjustment to perform on the panel.
// TEST:find::tests[mode_sync_reconciles_regex_availability_changes]
pub fn mode_sync(sent: Option<&Sent>, words: &str, regex: bool, waiting: bool) -> ModeSync {
    if words.is_empty() {
        return ModeSync::Keep;
    }
    match (sent, regex) {
        (Some(sent), false) if sent.regex => ModeSync::Downgraded {
            wait: sent.words != words && !waiting,
        },
        (Some(sent), true) if !sent.regex => ModeSync::ClearForPattern,
        (None, false) if !waiting => ModeSync::WaitPlain,
        _ => ModeSync::Keep,
    }
}

/// The line for the state of a search.
///
/// # Parameters
/// - `typed`: whether the text field holds anything.
/// - `progress`: how far the view's search is.
/// - `problem`: what went wrong with the search of a regular expression, if anything.
/// - `hold`: what the words wait for (a search that is not started yet says so instead of the old count).
///
/// # Returns
/// The line to show.
// TEST:find::tests[the_label_follows_the_search, a_problem_is_said_instead_of_the_count, a_waiting_search_says_what_it_waits_for]
pub fn label(
    typed: bool,
    progress: SearchProgress,
    problem: Option<FindProblem>,
    hold: Hold,
) -> FindLabel {
    if !typed {
        FindLabel::Empty
    } else if hold == Hold::Enter {
        FindLabel::Confirm
    } else if hold == Hold::Rest {
        FindLabel::Searching(0)
    } else if let Some(problem) = problem {
        match problem {
            FindProblem::BadPattern => FindLabel::BadPattern,
            FindProblem::Failed => FindLabel::Failed,
        }
    } else if !progress.complete {
        FindLabel::Searching(progress.total)
    } else if progress.total == 0 {
        FindLabel::NoMatch
    } else if let Some(index) = progress.selected {
        FindLabel::Of(index + 1, progress.total)
    } else {
        FindLabel::Matches(progress.total)
    }
}

/// How many rows of the list fit in a window: the most that [`LIST_ROWS`] allows, and no more than leaves the terminal
/// below the panel a quarter of the window.
///
/// # Parameters
/// - `height`: the window's height in pixels.
/// - `frame`: the height of the panel without its list, in pixels, counted from the window's top (the gap above the
///   panel included).
/// - `row`: the height of one row in pixels.
///
/// # Returns
/// The number of rows, at least one.
// TEST:find::tests[a_short_window_shows_fewer_rows]
pub fn rows_that_fit(height: f32, frame: f32, row: f32) -> usize {
    if row <= 0.0 || height.is_nan() {
        return LIST_ROWS;
    }
    let room = height * MAX_SHARE - frame;
    ((room / row).floor().max(1.0) as usize).min(LIST_ROWS)
}

/// Which matches of the newest-to-oldest list the find page shows: `rows` of them around the selected one (the first
/// ones when none is selected), moved back from the end of the list so the rows stay full.
///
/// # Parameters
/// - `total`: how many matches there are.
/// - `selected`: the selected match's place in the list, if any.
/// - `rows`: how many rows the list has room for.
///
/// # Returns
/// The places to show, from the lowest (the newest match); empty when there is no match.
// TEST:find::tests[the_list_shows_a_few_matches_around_the_selected_one]
pub fn window(total: usize, selected: Option<usize>, rows: usize) -> Range<usize> {
    if total == 0 || rows == 0 {
        return 0..0;
    }
    let first = selected
        .unwrap_or(0)
        .min(total - 1)
        .saturating_sub(rows / 2);
    let end = (first + rows).min(total);
    end.saturating_sub(rows)..end
}

/// Where the list of the find page is scrolled to. The list follows the selected match until the person scrolls it by
/// hand (the wheel, or the bar); stepping to another match, or a new search, makes it follow again.
///
/// The list is drawn with the newest match at the bottom, so the places shown are counted from the bottom: a wheel
/// turned up (toward older text) raises the first place shown.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ListScroll {
    /// The first place shown (the newest of the rows on show), when the person scrolled by hand; `None` follows the
    /// selected match.
    start: Option<usize>,
    /// What the wheel turned that is less than a row so far, in rows (a trackpad sends small steps).
    wheel: f32,
}

impl ListScroll {
    /// Goes back to following the selected match.
    // TEST:find::tests[stepping_to_a_match_makes_the_list_follow_again]
    pub fn follow(&mut self) {
        *self = Self::default();
    }

    /// Which places of the list to show.
    ///
    /// # Parameters
    /// - `total`: how many matches there are.
    /// - `selected`: the selected match's place, if any.
    /// - `rows`: how many rows the list has room for.
    ///
    /// # Returns
    /// The places, from the lowest (the newest match).
    // TEST:find::tests[the_wheel_moves_the_list_by_rows_and_stops_at_its_ends]
    pub fn window(&self, total: usize, selected: Option<usize>, rows: usize) -> Range<usize> {
        match self.start {
            None => window(total, selected, rows),
            Some(start) => {
                let start = clamp_start(start, total, rows);
                start..(start + rows).min(total)
            }
        }
    }

    /// Scrolls by what the wheel turned.
    ///
    /// # Parameters
    /// - `delta`: the turn in rows; positive shows older matches (the list moves down), negative newer ones.
    /// - `total`: how many matches there are.
    /// - `selected`: the selected match's place, if any (where a list that follows starts from).
    /// - `rows`: how many rows the list has room for.
    ///
    /// # Returns
    /// Whether the list moved.
    // TEST:find::tests[the_wheel_moves_the_list_by_rows_and_stops_at_its_ends]
    pub fn turn(&mut self, delta: f32, total: usize, selected: Option<usize>, rows: usize) -> bool {
        self.wheel += delta;
        let whole = self.wheel.trunc();
        if whole == 0.0 {
            return false;
        }
        self.wheel -= whole;
        let from = self.window(total, selected, rows).start;
        let moved = from as i64 + whole as i64;
        let start = clamp_start(usize::try_from(moved.max(0)).unwrap_or(0), total, rows);
        // At an end the rest of the turn is not kept: it would make the list start moving back late.
        if start == from {
            self.wheel = 0.0;
            return false;
        }
        self.start = Some(start);
        true
    }

    /// Scrolls to where the person put the thumb of the bar.
    ///
    /// # Parameters
    /// - `at`: the pointer's place along the bar, from 0 (its top, the oldest matches) to 1 (its bottom).
    /// - `total`: how many matches there are.
    /// - `rows`: how many rows the list has room for.
    ///
    /// # Returns
    /// Whether the list moved (it can only if the matches do not fit).
    // TEST:find::tests[the_thumb_follows_the_pointer_and_the_list_the_thumb]
    pub fn drag(&mut self, at: f32, total: usize, rows: usize, selected: Option<usize>) -> bool {
        if total <= rows {
            return false;
        }
        let before = self.window(total, selected, rows).start;
        let start = start_at(at, total, rows);
        self.wheel = 0.0;
        self.start = Some(start);
        start != before
    }
}

/// Holds a first place inside the list: the last row of the list is at the bottom of the screen, so the first place
/// shown can be at most `total - rows`.
///
/// # Parameters
/// - `start`: the first place shown.
/// - `total`: how many matches there are.
/// - `rows`: how many rows the list has room for.
fn clamp_start(start: usize, total: usize, rows: usize) -> usize {
    start.min(total.saturating_sub(rows))
}

/// The thumb of the list's scroll bar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Thumb {
    /// Where the thumb starts, as a share of the bar from its top (0) to its bottom.
    pub top: f32,
    /// How long the thumb is, as a share of the bar.
    pub length: f32,
}

/// The thumb for the places that are on show. The top of the bar is the oldest match, the bottom the newest, as in the
/// list.
///
/// # Parameters
/// - `total`: how many matches there are.
/// - `shown`: the places on show.
///
/// # Returns
/// The thumb, or `None` when the whole list is on show (no bar is needed).
// TEST:find::tests[the_thumb_follows_the_pointer_and_the_list_the_thumb]
pub fn thumb(total: usize, shown: &Range<usize>) -> Option<Thumb> {
    let rows = shown.len();
    if total <= rows || rows == 0 {
        return None;
    }
    let length = (rows as f32 / total as f32).clamp(MIN_THUMB, 1.0);
    let farthest = (total - rows) as f32;
    // How far the list is from its oldest end: the thumb is at the top there.
    let from_top = (farthest - clamp_start(shown.start, total, rows) as f32) / farthest;
    Some(Thumb {
        top: from_top * (1.0 - length),
        length,
    })
}

/// The first place to show for a pointer on the bar: the thumb is centred on the pointer, as far as the bar allows.
///
/// # Parameters
/// - `at`: the pointer's place along the bar, from 0 (its top) to 1 (its bottom); outside that it is held to the ends.
/// - `total`: how many matches there are.
/// - `rows`: how many rows the list has room for.
///
/// # Returns
/// The first place shown (the newest of the rows on show).
// TEST:find::tests[the_thumb_follows_the_pointer_and_the_list_the_thumb]
pub fn start_at(at: f32, total: usize, rows: usize) -> usize {
    if total <= rows || rows == 0 {
        return 0;
    }
    let length = (rows as f32 / total as f32).clamp(MIN_THUMB, 1.0);
    // The share of the way the thumb can go that the pointer has covered (its middle is where the pointer is).
    let share = ((at.clamp(0.0, 1.0) - length / 2.0) / (1.0 - length)).clamp(0.0, 1.0);
    let farthest = total - rows;
    farthest - (share * farthest as f32).round() as usize
}

/// A line of the terminal made ready for a row of the list: cut at the front when its first match is far from the
/// start, with the byte ranges of the matches to colour.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snippet {
    /// The text to show.
    pub text: String,
    /// The matches in `text`, as byte ranges that fall on character boundaries.
    pub marks: Vec<Range<usize>>,
}

/// What the list marks in a line: the words as typed, or the regular expression that the search runs.
#[derive(Clone, Debug)]
pub enum Matcher {
    /// The words as typed; ASCII letters are compared without case, everything else byte for byte.
    Literal(String),
    /// A regular expression, compiled the way the search compiles it (see `dogr_term::pattern::compile`).
    Pattern(Regex),
}

impl Matcher {
    /// A matcher for words typed as they are.
    ///
    /// # Parameters
    /// - `needle`: the words.
    pub fn literal(needle: &str) -> Self {
        Self::Literal(needle.to_owned())
    }

    /// A matcher for a regular expression.
    ///
    /// # Parameters
    /// - `pattern`: the text of the expression.
    ///
    /// # Returns
    /// The matcher, or `None` when the text is not a valid expression (nothing is marked then, and the list is empty
    /// anyway because the search refused it).
    // TEST:find::tests[a_snippet_marks_what_a_pattern_matches]
    pub fn pattern(pattern: &str) -> Option<Self> {
        dogr_term::pattern::compile(pattern).ok().map(Self::Pattern)
    }

    /// Where the matcher finds something in a line.
    ///
    /// # Parameters
    /// - `text`: the line.
    ///
    /// # Returns
    /// The byte ranges, each on character boundaries, left to right without overlaps.
    fn occurrences(&self, text: &str) -> Vec<Range<usize>> {
        match self {
            Self::Literal(needle) => occurrences(text, needle),
            Self::Pattern(regex) => dogr_term::pattern::occurrences(regex, text),
        }
    }
}

/// Prepares a line for the list: leading spaces dropped, every place where the matcher finds something marked (the
/// search ignores the case of ASCII letters and nothing else, so the marks do the same), and the front cut off when the
/// first mark would sit too far to the right to be seen.
///
/// # Parameters
/// - `line`: the text of the terminal row.
/// - `matcher`: what was searched for.
///
/// # Returns
/// The text and the marks.
// TEST:find::tests[a_snippet_marks_every_match_and_keeps_the_first_in_sight, a_snippet_marks_what_a_pattern_matches]
pub fn snippet(line: &str, matcher: &Matcher) -> Snippet {
    // The matches are looked for in the whole line first: leading spaces may belong to the words that were typed, so
    // they are only dropped as far as no match starts in them.
    let found = matcher.occurrences(line);
    let lead = line.len() - line.trim_start().len();
    let dropped = found.first().map_or(lead, |range| range.start.min(lead));
    let line = &line[dropped..];
    let found: Vec<Range<usize>> = found
        .into_iter()
        .map(|range| range.start - dropped..range.end - dropped)
        .collect();
    let first = found.first().map_or(0, |range| range.start);
    // Characters in front of the first match; a long run is replaced by the cut mark.
    let before = line[..first].chars().count();
    if before <= LEAD + CUT.chars().count() {
        return Snippet {
            text: line.to_owned(),
            marks: found,
        };
    }
    let skip = before - LEAD;
    let at = line.char_indices().nth(skip).map_or(first, |(at, _)| at);
    let marks = found
        .into_iter()
        .map(|range| range.start - at + CUT.len()..range.end - at + CUT.len())
        .collect();
    Snippet {
        text: format!("{CUT}{}", &line[at..]),
        marks,
    }
}

/// Whether a row on show is still the match that is at its place in the terminal's list now. The list is read a moment
/// before a click, and the terminal goes on printing, so a place can have come to hold another match.
///
/// # Parameters
/// - `shown`: the row the person sees (`None` when it is not in the list on show).
/// - `now`: what the terminal's list holds at that place now (`None` when the place is empty).
///
/// # Returns
/// `true` when both exist and say the same (the same row of the history with the same text).
// TEST:find::tests[a_stale_row_is_not_followed]
pub fn same_row(shown: Option<&SearchLine>, now: Option<&SearchLine>) -> bool {
    matches!((shown, now), (Some(a), Some(b)) if a == b)
}

/// Where `needle` occurs in `text`, ASCII letters compared without case and everything else byte for byte, left to
/// right without overlaps.
///
/// # Parameters
/// - `text`: where to look.
/// - `needle`: what to look for (nothing is found for an empty one).
///
/// # Returns
/// The byte ranges, each starting and ending on a character boundary.
fn occurrences(text: &str, needle: &str) -> Vec<Range<usize>> {
    let (hay, pin) = (text.as_bytes(), needle.as_bytes());
    let mut found = Vec::new();
    if pin.is_empty() || pin.len() > hay.len() {
        return found;
    }
    let mut at = 0;
    while at + pin.len() <= hay.len() {
        let end = at + pin.len();
        if text.is_char_boundary(at)
            && text.is_char_boundary(end)
            && hay[at..end].eq_ignore_ascii_case(pin)
        {
            found.push(at..end);
            at = end;
        } else {
            at += 1;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A search state for a test.
    fn progress(total: usize, selected: Option<usize>, complete: bool) -> SearchProgress {
        SearchProgress {
            total,
            selected,
            complete,
        }
    }

    /// Each state of a search has its own line, and nothing typed says nothing whatever the view reports.
    #[test]
    fn the_label_follows_the_search() {
        let said = |typed, state| label(typed, state, None, Hold::None);
        assert_eq!(said(false, progress(4, Some(1), true)), FindLabel::Empty);
        assert_eq!(
            said(true, progress(0, None, false)),
            FindLabel::Searching(0)
        );
        assert_eq!(
            said(true, progress(7, None, false)),
            FindLabel::Searching(7)
        );
        assert_eq!(said(true, progress(0, None, true)), FindLabel::NoMatch);
        assert_eq!(said(true, progress(5, Some(0), true)), FindLabel::Of(1, 5));
        assert_eq!(said(true, progress(5, Some(4), true)), FindLabel::Of(5, 5));
        assert_eq!(said(true, progress(3, None, true)), FindLabel::Matches(3));
    }

    /// A refused pattern or a failed read of the history is said in place of the count, and only when something was typed.
    #[test]
    fn a_problem_is_said_instead_of_the_count() {
        let state = progress(3, Some(0), true);
        assert_eq!(
            label(true, state, Some(FindProblem::BadPattern), Hold::None),
            FindLabel::BadPattern
        );
        assert_eq!(
            label(true, state, Some(FindProblem::Failed), Hold::None),
            FindLabel::Failed
        );
        assert_eq!(
            label(false, state, Some(FindProblem::BadPattern), Hold::None),
            FindLabel::Empty
        );
    }

    /// A search that has not started says what it waits for in place of the count of the search before it, and only when
    /// something was typed.
    #[test]
    fn a_waiting_search_says_what_it_waits_for() {
        let old = progress(9, Some(2), true);
        assert_eq!(
            label(true, old, None, Hold::Enter),
            FindLabel::Confirm,
            "a pattern asks for Enter"
        );
        assert_eq!(
            label(true, old, None, Hold::Rest),
            FindLabel::Searching(0),
            "plain words are about to be searched"
        );
        assert_eq!(label(false, old, None, Hold::Enter), FindLabel::Empty);
    }

    /// A pattern waits for Enter, plain words wait for the rest of the typing, and words that were searched (read the same
    /// way) or no words at all wait for nothing. Reading the same words the other way is a new search.
    #[test]
    fn a_pattern_waits_for_enter_and_plain_words_for_the_rest() {
        let sent = |words: &str, regex| Sent {
            words: words.to_owned(),
            regex,
        };
        assert_eq!(hold(None, "a.*", true), Hold::Enter);
        assert_eq!(hold(None, "abc", false), Hold::Rest);
        assert_eq!(hold(None, "", true), Hold::None);
        assert_eq!(hold(Some(&sent("abc", false)), "abc", false), Hold::None);
        assert_eq!(hold(Some(&sent("a.*", true)), "a.*", true), Hold::None);
        assert_eq!(hold(Some(&sent("ab", true)), "abc", true), Hold::Enter);
        assert_eq!(hold(Some(&sent("abc", false)), "abc", true), Hold::Enter);
        assert_eq!(hold(Some(&sent("abc", true)), "abc", false), Hold::Rest);
    }
    /// A click follows a row only when the terminal's list still holds the very same line at that place.
    #[test]
    fn a_stale_row_is_not_followed() {
        let line = |index, row, text: &str| SearchLine {
            index,
            row,
            text: text.to_owned(),
        };
        let shown = line(2, 40, "error: one");
        assert!(same_row(Some(&shown), Some(&shown.clone())));
        // The same place now holds another line (new output pushed the matches along).
        assert!(!same_row(Some(&shown), Some(&line(2, 41, "error: one"))));
        assert!(!same_row(Some(&shown), Some(&line(2, 40, "error: two"))));
        // The place is empty now, or the row was not on show.
        assert!(!same_row(Some(&shown), None));
        assert!(!same_row(None, Some(&shown)));
        assert!(!same_row(None, None));
    }

    /// Spaces that the typed words start with belong to the match, so they stay in the line and are marked.
    #[test]
    fn a_snippet_keeps_the_spaces_that_belong_to_the_match() {
        let spaced = snippet("    needle here", &Matcher::literal("  needle"));
        assert_eq!(spaced.text, "  needle here");
        assert_eq!(spaced.marks, vec![0..8]);
        // Words that do not start with spaces still drop the indent.
        let plain = snippet("    needle here", &Matcher::literal("needle"));
        assert_eq!(plain.text, "needle here");
        assert_eq!(plain.marks, vec![0..6]);
        // No match at all: the indent goes as before.
        assert_eq!(snippet("   abc", &Matcher::literal("zzz")).text, "abc");
    }

    /// The list shows its rows around the selected match, moves back from the end, and starts at the newest when
    /// nothing is selected.
    #[test]
    fn the_list_shows_a_few_matches_around_the_selected_one() {
        assert_eq!(window(0, None, 5), 0..0);
        assert_eq!(window(3, None, 5), 0..3);
        assert_eq!(window(401, None, 5), 0..5);
        assert_eq!(window(401, Some(0), 5), 0..5);
        assert_eq!(window(401, Some(1), 5), 0..5);
        assert_eq!(window(401, Some(2), 5), 0..5);
        assert_eq!(window(401, Some(3), 5), 1..6);
        assert_eq!(window(401, Some(200), 5), 198..203);
        assert_eq!(window(401, Some(399), 5), 396..401);
        assert_eq!(window(401, Some(400), 5), 396..401);
        assert_eq!(window(4, Some(3), 5), 0..4);
        // A selection beyond the end (the matches changed under it) is held to the last one.
        assert_eq!(window(10, Some(99), 5), 5..10);
        // The full list of twenty rows.
        assert_eq!(window(401, Some(200), LIST_ROWS), 190..210);
        assert_eq!(window(401, None, LIST_ROWS), 0..20);
        // No room for a row: nothing.
        assert_eq!(window(10, Some(3), 0), 0..0);
    }

    /// A short window shows fewer rows, a tall one at most twenty, and a window too short for the panel still shows one.
    #[test]
    fn a_short_window_shows_fewer_rows() {
        // 1000 px high: 75% is 750 px, less the 100 px frame leaves 650 px, 28 px a row: 23 rows, held to 20.
        assert_eq!(rows_that_fit(1000.0, 100.0, 28.0), LIST_ROWS);
        // 400 px high: 300 - 100 = 200 px: 7 rows.
        assert_eq!(rows_that_fit(400.0, 100.0, 28.0), 7);
        // Nothing left: one row anyway.
        assert_eq!(rows_that_fit(100.0, 100.0, 28.0), 1);
        // A size that is not known yet keeps the full list.
        assert_eq!(rows_that_fit(f32::NAN, 100.0, 28.0), LIST_ROWS);
        assert_eq!(rows_that_fit(1000.0, 100.0, 0.0), LIST_ROWS);
    }

    /// The wheel moves the list by whole rows (small turns add up), shows older matches for a positive turn, and
    /// stops at both ends of the list without keeping what it could not move.
    #[test]
    fn the_wheel_moves_the_list_by_rows_and_stops_at_its_ends() {
        let mut scroll = ListScroll::default();
        // Following the selected match: 100 matches, 20 rows, the 51st selected (place 50): places 40..60.
        assert_eq!(scroll.window(100, Some(50), 20), 40..60);
        // A turn of less than a row moves nothing yet, two of them move one row (older: the list starts later).
        assert!(!scroll.turn(0.4, 100, Some(50), 20));
        assert!(scroll.turn(0.7, 100, Some(50), 20));
        assert_eq!(scroll.window(100, Some(50), 20), 41..61);
        // A turn in the other way shows newer matches.
        assert!(scroll.turn(-3.0, 100, Some(50), 20));
        assert_eq!(scroll.window(100, Some(50), 20), 39..59);
        // The newest end and the oldest end hold the list.
        assert!(scroll.turn(-500.0, 100, Some(50), 20));
        assert_eq!(scroll.window(100, Some(50), 20), 0..20);
        assert!(!scroll.turn(-1.0, 100, Some(50), 20));
        assert!(scroll.turn(500.0, 100, Some(50), 20));
        assert_eq!(scroll.window(100, Some(50), 20), 80..100);
        assert!(!scroll.turn(1.0, 100, Some(50), 20));
        // The matches shrank under a scrolled list (the search was typed over): the start is held inside.
        assert_eq!(scroll.window(30, None, 20), 10..30);
        // A list that fits does not move.
        let mut small = ListScroll::default();
        assert!(!small.turn(5.0, 12, None, 20));
        assert_eq!(small.window(12, None, 20), 0..12);
    }

    /// Stepping to another match or a new search makes the list follow the selection again.
    #[test]
    fn stepping_to_a_match_makes_the_list_follow_again() {
        let mut scroll = ListScroll::default();
        assert!(scroll.turn(30.0, 100, Some(50), 20));
        assert_eq!(scroll.window(100, Some(50), 20), 70..90);
        scroll.follow();
        assert_eq!(scroll.window(100, Some(50), 20), 40..60);
        // A fraction of a row left over from the wheel is forgotten too.
        assert!(!scroll.turn(0.6, 100, Some(50), 20));
        scroll.follow();
        assert!(!scroll.turn(0.6, 100, Some(50), 20));
    }

    /// The thumb is as long as the share of the list on show, sits at the top for the oldest matches and at the bottom
    /// for the newest; a pointer on the bar puts the list where the thumb would be centred on it.
    #[test]
    fn the_thumb_follows_the_pointer_and_the_list_the_thumb() {
        // Nothing to scroll: no thumb.
        assert_eq!(thumb(10, &(0..10)), None);
        assert_eq!(thumb(0, &(0..0)), None);
        // 100 matches, 20 on show: the thumb is a fifth of the bar. The newest matches are at the bottom.
        let newest = thumb(100, &(0..20)).unwrap();
        assert!((newest.length - 0.2).abs() < 1e-6);
        assert!((newest.top - 0.8).abs() < 1e-6);
        let oldest = thumb(100, &(80..100)).unwrap();
        assert!(oldest.top.abs() < 1e-6);
        // A very long list keeps a thumb that can be grabbed.
        let thin = thumb(100_000, &(0..20)).unwrap();
        assert!((thin.length - MIN_THUMB).abs() < 1e-6);
        // The pointer at the ends of the bar shows the ends of the list, in the middle the middle.
        assert_eq!(start_at(0.0, 100, 20), 80);
        assert_eq!(start_at(1.0, 100, 20), 0);
        assert_eq!(start_at(0.5, 100, 20), 40);
        // Beyond the bar is held to its ends.
        assert_eq!(start_at(-3.0, 100, 20), 80);
        assert_eq!(start_at(7.0, 100, 20), 0);
        // The list that fits is at 0.
        assert_eq!(start_at(0.5, 10, 20), 0);
        // The thumb of a dragged list sits under the pointer.
        let mut scroll = ListScroll::default();
        assert!(scroll.drag(0.5, 100, 20, Some(0)));
        let shown = scroll.window(100, Some(0), 20);
        let thumb = thumb(100, &shown).unwrap();
        assert!((thumb.top + thumb.length / 2.0 - 0.5).abs() < 0.03);
        // A drag that lands where the list already is moves nothing; a list that fits cannot be dragged.
        assert!(!scroll.drag(0.5, 100, 20, Some(0)));
        assert!(!ListScroll::default().drag(0.5, 10, 20, None));
    }

    /// Every place of the words is marked without regard to ASCII case, a front far from the first mark is cut with
    /// the mark that says so, and the marks fall on character boundaries.
    #[test]
    fn a_snippet_marks_every_match_and_keeps_the_first_in_sight() {
        let short = snippet("   Error: an error", &Matcher::literal("error"));
        assert_eq!(short.text, "Error: an error");
        assert_eq!(short.marks, vec![0..5, 10..15]);
        // Not an ASCII letter: no folding (the search does not fold it either).
        assert_eq!(
            snippet("\u{c4}rger \u{e4}rger", &Matcher::literal("\u{e4}rger")).marks,
            vec![7..13]
        );
        // Nothing typed, nothing marked.
        assert!(snippet("abc", &Matcher::literal("")).marks.is_empty());
        // A far first match: the front is cut and the marks follow the text.
        let line = format!("{}needle and needle", "x".repeat(60));
        let cut = snippet(&line, &Matcher::literal("needle"));
        assert!(cut.text.starts_with('\u{2026}'));
        assert_eq!(cut.marks.len(), 2);
        for mark in &cut.marks {
            assert_eq!(&cut.text[mark.clone()], "needle");
        }
        assert!(cut.text.chars().count() < line.chars().count());
        // Wide characters in front are counted as characters, not bytes.
        let wide = format!("{}needle", "\u{65e5}".repeat(40));
        let cut = snippet(&wide, &Matcher::literal("needle"));
        assert_eq!(&cut.text[cut.marks[0].clone()], "needle");
        // A match that goes on to the next row is not in this row: no mark, nothing breaks.
        assert!(
            snippet("end of the ro", &Matcher::literal("row now"))
                .marks
                .is_empty()
        );
    }

    /// A pattern marks what it matches (without case, as the search does), a bad one marks nothing, and the cut at
    /// the front works as it does for words.
    #[test]
    fn a_snippet_marks_what_a_pattern_matches() {
        let matcher = Matcher::pattern(r"err(or)?\s\d+").expect("a valid pattern");
        let shown = snippet("   ERROR 42 and err 7 here", &matcher);
        assert_eq!(shown.text, "ERROR 42 and err 7 here");
        assert_eq!(shown.marks, vec![0..8, 13..18]);
        assert!(Matcher::pattern("(unclosed").is_none());
        // An expression that matches nothing, or only the empty text, marks nothing.
        let none = Matcher::pattern("zzz|x*").expect("a valid pattern");
        assert!(snippet("abc", &none).marks.is_empty());
        let line = format!("{}id=17", "x".repeat(60));
        let cut = snippet(&line, &Matcher::pattern(r"id=\d+").unwrap());
        assert!(cut.text.starts_with('\u{2026}'));
        assert_eq!(&cut.text[cut.marks[0].clone()], "id=17");
    }

    /// Reconciling the sent mode keeps the panel from getting stuck when a pane enters or leaves the alternate screen (of a
    /// backend that cannot search its history for a pattern: only there does the ability come and go).
    #[test]
    fn mode_sync_reconciles_regex_availability_changes() {
        let plain = Sent {
            words: "foo".into(),
            regex: false,
        };
        let pattern = Sent {
            words: "foo.*".into(),
            regex: true,
        };
        // Empty field or matching modes need no adjustment.
        assert_eq!(mode_sync(Some(&pattern), "", false, false), ModeSync::Keep);
        assert_eq!(mode_sync(Some(&plain), "foo", false, false), ModeSync::Keep);
        assert_eq!(
            mode_sync(Some(&pattern), "foo.*", true, false),
            ModeSync::Keep
        );
        // Leaving the alternate screen while a pattern is active downgrades the sent mode to plain text.
        assert_eq!(
            mode_sync(Some(&pattern), "foo.*", false, false),
            ModeSync::Downgraded { wait: false }
        );
        assert_eq!(
            mode_sync(Some(&pattern), "bar", false, false),
            ModeSync::Downgraded { wait: true }
        );
        assert_eq!(
            mode_sync(Some(&pattern), "bar", false, true),
            ModeSync::Downgraded { wait: false }
        );
        // Leaving the alternate screen while a pattern waited for Enter starts the plain-text wait.
        assert_eq!(mode_sync(None, "foo.*", false, false), ModeSync::WaitPlain);
        assert_eq!(mode_sync(None, "foo.*", false, true), ModeSync::Keep);
        // Entering the alternate screen with pattern mode remembered clears plain matches and waits for Enter.
        assert_eq!(
            mode_sync(Some(&plain), "foo", true, false),
            ModeSync::ClearForPattern
        );
    }
}
