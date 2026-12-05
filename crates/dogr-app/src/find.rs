//! What the find page of the search panel says about a terminal's search.
//!
//! The search itself runs in the terminal view (`dogr_term::view::TerminalView::find_set` and the others, on
//! libghostty's search); the find page shows one short line about it: nothing typed yet, still counting, no match,
//! which match of how many. Under the field it lists a few matches with the line each is on. This module holds those
//! decisions as plain data with no window, so the words and the choices can be tested.
use dogr_term::vt::{SearchLine, SearchProgress};
use std::ops::Range;

/// How many matches the list of the find page shows at once.
pub const LIST_ROWS: usize = 5;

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
}

/// The line for the state of a search.
///
/// # Parameters
/// - `typed`: whether the text field holds anything.
/// - `progress`: how far the view's search is.
///
/// # Returns
/// The line to show.
// TEST:find::tests[the_label_follows_the_search]
pub fn label(typed: bool, progress: SearchProgress) -> FindLabel {
    if !typed {
        FindLabel::Empty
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

/// Which matches of the newest-to-oldest list the find page shows: a few around the selected one (the first few
/// when none is selected), moved back from the end of the list so the rows stay full.
///
/// # Parameters
/// - `total`: how many matches there are.
/// - `selected`: the selected match's place in the list, if any.
///
/// # Returns
/// The places to show, from the lowest (the newest match); empty when there is no match.
// TEST:find::tests[the_list_shows_a_few_matches_around_the_selected_one]
pub fn window(total: usize, selected: Option<usize>) -> Range<usize> {
    if total == 0 {
        return 0..0;
    }
    let first = selected
        .unwrap_or(0)
        .min(total - 1)
        .saturating_sub(LIST_ROWS / 2);
    let end = (first + LIST_ROWS).min(total);
    end.saturating_sub(LIST_ROWS)..end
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

/// Prepares a line for the list: leading spaces dropped, every place where the words occur marked (the search ignores
/// the case of ASCII letters and nothing else, so the marks do the same), and the front cut off when the first mark
/// would sit too far to the right to be seen.
///
/// # Parameters
/// - `line`: the text of the terminal row.
/// - `needle`: the words that were searched for.
///
/// # Returns
/// The text and the marks.
// TEST:find::tests[a_snippet_marks_every_match_and_keeps_the_first_in_sight]
pub fn snippet(line: &str, needle: &str) -> Snippet {
    // The matches are looked for in the whole line first: leading spaces may belong to the words that were typed, so
    // they are only dropped as far as no match starts in them.
    let found = occurrences(line, needle);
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
        assert_eq!(label(false, progress(4, Some(1), true)), FindLabel::Empty);
        assert_eq!(
            label(true, progress(0, None, false)),
            FindLabel::Searching(0)
        );
        assert_eq!(
            label(true, progress(7, None, false)),
            FindLabel::Searching(7)
        );
        assert_eq!(label(true, progress(0, None, true)), FindLabel::NoMatch);
        assert_eq!(label(true, progress(5, Some(0), true)), FindLabel::Of(1, 5));
        assert_eq!(label(true, progress(5, Some(4), true)), FindLabel::Of(5, 5));
        assert_eq!(label(true, progress(3, None, true)), FindLabel::Matches(3));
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
        let spaced = snippet("    needle here", "  needle");
        assert_eq!(spaced.text, "  needle here");
        assert_eq!(spaced.marks, vec![0..8]);
        // Words that do not start with spaces still drop the indent.
        let plain = snippet("    needle here", "needle");
        assert_eq!(plain.text, "needle here");
        assert_eq!(plain.marks, vec![0..6]);
        // No match at all: the indent goes as before.
        assert_eq!(snippet("   abc", "zzz").text, "abc");
    }

    /// The list shows five matches around the selected one, moves back from the end, and starts at the newest when
    /// nothing is selected.
    #[test]
    fn the_list_shows_a_few_matches_around_the_selected_one() {
        assert_eq!(window(0, None), 0..0);
        assert_eq!(window(3, None), 0..3);
        assert_eq!(window(401, None), 0..5);
        assert_eq!(window(401, Some(0)), 0..5);
        assert_eq!(window(401, Some(1)), 0..5);
        assert_eq!(window(401, Some(2)), 0..5);
        assert_eq!(window(401, Some(3)), 1..6);
        assert_eq!(window(401, Some(200)), 198..203);
        assert_eq!(window(401, Some(399)), 396..401);
        assert_eq!(window(401, Some(400)), 396..401);
        assert_eq!(window(4, Some(3)), 0..4);
        // A selection beyond the end (the matches changed under it) is held to the last one.
        assert_eq!(window(10, Some(99)), 5..10);
    }

    /// Every place of the words is marked without regard to ASCII case, a front far from the first mark is cut with
    /// the mark that says so, and the marks fall on character boundaries.
    #[test]
    fn a_snippet_marks_every_match_and_keeps_the_first_in_sight() {
        let short = snippet("   Error: an error", "error");
        assert_eq!(short.text, "Error: an error");
        assert_eq!(short.marks, vec![0..5, 10..15]);
        // Not an ASCII letter: no folding (the search does not fold it either).
        assert_eq!(
            snippet("\u{c4}rger \u{e4}rger", "\u{e4}rger").marks,
            vec![7..13]
        );
        // Nothing typed, nothing marked.
        assert!(snippet("abc", "").marks.is_empty());
        // A far first match: the front is cut and the marks follow the text.
        let line = format!("{}needle and needle", "x".repeat(60));
        let cut = snippet(&line, "needle");
        assert!(cut.text.starts_with('\u{2026}'));
        assert_eq!(cut.marks.len(), 2);
        for mark in &cut.marks {
            assert_eq!(&cut.text[mark.clone()], "needle");
        }
        assert!(cut.text.chars().count() < line.chars().count());
        // Wide characters in front are counted as characters, not bytes.
        let wide = format!("{}needle", "\u{65e5}".repeat(40));
        let cut = snippet(&wide, "needle");
        assert_eq!(&cut.text[cut.marks[0].clone()], "needle");
        // A match that goes on to the next row is not in this row: no mark, nothing breaks.
        assert!(snippet("end of the ro", "row now").marks.is_empty());
    }
}
