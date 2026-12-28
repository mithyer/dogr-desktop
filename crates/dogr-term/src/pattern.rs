//! Searching by regular expression on the screen: the pattern the person types, and the highlight of its matches.
//!
//! The backend that stores the whole history finds the matches (dogr-backend reads the pattern with Rust's `regex`
//! crate); libghostty's own search only knows plain text, so it cannot draw them. This module compiles the pattern the
//! same way the backend does and finds its matches in the rows of one screen, so the view can draw them where the
//! text is. While a full-screen program has the alternate screen, which no backend stores, [`ScreenFound`] makes the list
//! of the matches from those rows, too. Plain data over [`Cell`] rows: no window, no libghostty, so it is tested alone.
use crate::history::step;
use crate::vt::{Cell, SearchLine, SearchProgress, SearchSpan};
use regex::{Regex, RegexBuilder};
use std::ops::Range;
use std::rc::Rc;

/// The largest compiled program of a pattern, in bytes. The same limit as dogr-backend's, so a pattern that is too big
/// for one side is refused by both and the person sees the same answer.
const SIZE_LIMIT: usize = 1 << 20;

/// Compiles a pattern the way dogr-backend does: ignoring case, with a size limit.
///
/// # Parameters
/// - `pattern`: the text the person typed, in the `regex` crate's syntax.
///
/// # Returns
/// The pattern, or why it is not one (a syntax error, or a program over the limit).
// TEST:pattern::tests[a_pattern_ignores_case_and_a_wrong_one_is_refused]
pub fn compile(pattern: &str) -> Result<Regex, regex::Error> {
    RegexBuilder::new(pattern)
        .case_insensitive(true)
        .size_limit(SIZE_LIMIT)
        .dfa_size_limit(SIZE_LIMIT)
        .build()
}

/// Where the non-empty matches of a pattern are in a text, left to right and not overlapping. An empty match (`a*`
/// between two letters) is left out, as the backend leaves it out: there is nothing to show or to jump to.
///
/// # Parameters
/// - `pattern`: the compiled pattern.
/// - `text`: the text to look in.
///
/// # Returns
/// The byte ranges, each on character boundaries.
// TEST:pattern::tests[an_empty_match_is_not_a_match]
pub fn occurrences(pattern: &Regex, text: &str) -> Vec<Range<usize>> {
    pattern
        .find_iter(text)
        .filter(|found| !found.is_empty())
        .map(|found| found.range())
        .collect()
}

/// One cell of a row, as it sits in the row's text.
#[derive(Clone, Copy)]
struct Place {
    /// Where the cell's text starts in the row's text.
    byte: usize,
    /// The cell's column.
    col: u16,
    /// How many columns the cell covers (2 for a wide character).
    width: u16,
}

/// The text of one row of cells and the place of each cell in it.
struct RowText {
    /// The row's text: a blank cell is a space, the second half of a wide character adds nothing, and the blank
    /// cells at the end of the row are cut off (they are not text, and a pattern such as `\s+$` must not find them).
    text: String,
    /// The cells that carry text, in order.
    places: Vec<Place>,
}

/// Reads a row of cells as text.
///
/// # Parameters
/// - `row`: the cells of the row.
///
/// # Returns
/// The text and where each of its cells is.
fn row_text(row: &[Cell]) -> RowText {
    let mut text = String::new();
    let mut places = Vec::new();
    // How many places and how many bytes the row has up to its last cell that holds anything but blank fill.
    let mut kept = (0, 0);
    let mut after_wide = false;
    for (col, cell) in row.iter().enumerate() {
        // The second half of a wide character has no text and was counted with the first half.
        if cell.text.is_empty() && after_wide {
            after_wide = false;
            continue;
        }
        after_wide = cell.wide;
        places.push(Place {
            byte: text.len(),
            col: u16::try_from(col).unwrap_or(u16::MAX),
            width: if cell.wide { 2 } else { 1 },
        });
        if cell.text.is_empty() {
            text.push(' ');
        } else {
            text.push_str(&cell.text);
            kept = (places.len(), text.len());
        }
    }
    places.truncate(kept.0);
    text.truncate(kept.1);
    RowText { text, places }
}

/// The columns of a pattern's matches in one row.
///
/// # Parameters
/// - `row`: the row as text.
/// - `pattern`: the compiled pattern.
///
/// # Returns
/// The first and the last column of every match, left to right (a wide character counts both of its columns).
// TEST:pattern::tests[matches_are_found_by_column_and_the_chosen_row_is_selected, a_wide_character_covers_two_columns]
fn columns(row: &RowText, pattern: &Regex) -> Vec<(u16, u16)> {
    let places = &row.places;
    if places.is_empty() {
        return Vec::new();
    }
    let cell = |count: usize| count.checked_sub(1).and_then(|index| places.get(index));
    occurrences(pattern, &row.text)
        .into_iter()
        .filter_map(|found| {
            // The cell the match starts in, and the cell its last byte is in (a match may start or end inside a cell
            // that holds several characters, such as a letter with a combining mark).
            let first = cell(places.partition_point(|place| place.byte <= found.start))?;
            let last = cell(places.partition_point(|place| place.byte < found.end))?;
            Some((first.col, last.col + last.width - 1))
        })
        .collect()
}

/// The highlights of a pattern on the rows of one screen.
///
/// A match is looked for in one row at a time, so one that runs over the end of a wrapped row is not drawn (the list
/// of matches, which the backend makes from whole lines, still has it).
///
/// # Parameters
/// - `rows`: the cells of the screen's rows.
/// - `pattern`: the compiled pattern.
/// - `top`: the number of the screen's first row in the whole scroll area (what `focus` is counted from).
/// - `focus`: the row of the selected match, if one is chosen; its matches are drawn as the selected ones.
///
/// # Returns
/// One span for every match, with the columns it covers (a wide character counts both of its columns).
// TEST:pattern::tests[matches_are_found_by_column_and_the_chosen_row_is_selected, a_wide_character_covers_two_columns, blank_cells_at_the_end_are_not_text]
pub fn spans(
    rows: &[Rc<Vec<Cell>>],
    pattern: &Regex,
    top: u64,
    focus: Option<u32>,
) -> Vec<SearchSpan> {
    let mut spans = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let selected = focus.is_some_and(|focus| top + index as u64 == u64::from(focus));
        for (start, end) in columns(&row_text(row), pattern) {
            spans.push(SearchSpan {
                row: u16::try_from(index).unwrap_or(u16::MAX),
                start,
                end,
                selected,
            });
        }
    }
    spans
}

/// One match on the screen.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ScreenHit {
    /// Its row, counted from the top of the screen.
    row: u16,
    /// Its first column.
    start: u16,
    /// Its last column.
    end: u16,
    /// The text of its row, shared by the matches of the row.
    text: Rc<str>,
}

/// The matches of a pattern on the screen that is on show, newest (lowest) first: the search of an expression while a
/// full-screen program has the alternate screen. No backend stores that screen, and it has nothing above it, so its rows
/// are all there is to search. They are read again with every picture that is drawn ([`ScreenFound::read`]).
#[derive(Debug, Default)]
pub struct ScreenFound {
    /// The matches, from the last row up and from right to left in a row: the order of libghostty's own list.
    hits: Vec<ScreenHit>,
    /// The match the person went to.
    selected: Option<usize>,
    /// Whether the screen was read at least once.
    complete: bool,
    /// Whether the matches changed since [`ScreenFound::take_news`] was last asked.
    news: bool,
}

impl ScreenFound {
    /// Reads the matches of the rows that are about to be drawn. The selected match stays selected where it went: its line
    /// is looked for by its text first (the program scrolled it), then a match at its place is taken (its line was written
    /// anew, such as one with a clock). With neither, nothing is selected any more.
    ///
    /// # Parameters
    /// - `rows`: the cells of the screen's rows.
    /// - `pattern`: the compiled pattern.
    ///
    /// # Returns
    /// The highlights, the selected match marked.
    // TEST:pattern::tests[the_screen_lists_its_matches_from_the_last_row_up, the_selected_match_is_followed_when_the_screen_changes]
    pub fn read(&mut self, rows: &[Rc<Vec<Cell>>], pattern: &Regex) -> Vec<SearchSpan> {
        let mut hits = Vec::new();
        for (index, row) in rows.iter().enumerate().rev() {
            let row = row_text(row);
            let found = columns(&row, pattern);
            if found.is_empty() {
                continue;
            }
            let text: Rc<str> = row.text.into();
            hits.extend(found.into_iter().rev().map(|(start, end)| ScreenHit {
                row: u16::try_from(index).unwrap_or(u16::MAX),
                start,
                end,
                text: text.clone(),
            }));
        }
        if !self.complete || hits != self.hits {
            let chosen = self.selected.and_then(|index| self.hits.get(index));
            self.selected = chosen.and_then(|chosen| {
                hits.iter()
                    .enumerate()
                    .filter(|(_, hit)| hit.start == chosen.start && hit.text == chosen.text)
                    .min_by_key(|(_, hit)| hit.row.abs_diff(chosen.row))
                    .map(|(index, _)| index)
                    .or_else(|| {
                        hits.iter()
                            .position(|hit| hit.row == chosen.row && hit.start == chosen.start)
                    })
            });
            self.hits = hits;
            self.complete = true;
            self.news = true;
        }
        self.hits
            .iter()
            .enumerate()
            .map(|(index, hit)| SearchSpan {
                row: hit.row,
                start: hit.start,
                end: hit.end,
                selected: self.selected == Some(index),
            })
            .collect()
    }

    /// Whether the matches changed since this was last asked.
    // TEST:pattern::tests[the_screen_lists_its_matches_from_the_last_row_up]
    pub fn take_news(&mut self) -> bool {
        std::mem::take(&mut self.news)
    }

    /// How far the search is, in the terms the find page reads: it is complete once the screen was read.
    pub fn progress(&self) -> SearchProgress {
        SearchProgress {
            total: self.hits.len(),
            selected: self.selected,
            complete: self.complete,
        }
    }

    /// A few matches from a place of the list, with the text of the line each is on.
    ///
    /// # Parameters
    /// - `from`: the first wanted place (0 is the newest match).
    /// - `count`: how many at most.
    // TEST:pattern::tests[the_screen_lists_its_matches_from_the_last_row_up]
    pub fn lines(&self, from: usize, count: usize) -> Vec<SearchLine> {
        self.hits
            .iter()
            .enumerate()
            .skip(from)
            .take(count)
            .map(|(index, hit)| SearchLine {
                index,
                row: u32::from(hit.row),
                text: hit.text.to_string(),
            })
            .collect()
    }

    /// Moves the selection to the next older match (`previous` false) or the next newer one, round the ends of the list.
    ///
    /// # Parameters
    /// - `previous`: the direction.
    ///
    /// # Returns
    /// Whether there was a match to go to.
    // TEST:pattern::tests[the_selected_match_is_followed_when_the_screen_changes]
    pub fn navigate(&mut self, previous: bool) -> bool {
        let next = step(self.hits.len(), self.selected, true, previous);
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
    // TEST:pattern::tests[the_selected_match_is_followed_when_the_screen_changes]
    pub fn select(&mut self, index: usize) -> bool {
        let there = index < self.hits.len();
        if there {
            self.selected = Some(index);
        }
        there
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A row of cells for a test: each character one cell, a `\u{0}` stands for a blank cell, and a wide character is
    /// followed by the empty cell that is its second half.
    fn row(text: &str) -> Rc<Vec<Cell>> {
        let mut cells = Vec::new();
        for ch in text.chars() {
            if ch == '\u{0}' {
                cells.push(Cell::default());
                continue;
            }
            let wide = ch.len_utf8() == 3;
            cells.push(Cell {
                text: ch.to_string(),
                wide,
                ..Cell::default()
            });
            if wide {
                cells.push(Cell::default());
            }
        }
        Rc::new(cells)
    }

    /// The pattern ignores case, and a pattern that is not one is refused.
    #[test]
    fn a_pattern_ignores_case_and_a_wrong_one_is_refused() {
        let found = compile("err(or)?").unwrap();
        assert_eq!(
            occurrences(&found, "an ERROR and an Err"),
            vec![3..8, 16..19]
        );
        assert!(compile("(").is_err());
        assert!(compile("[a-").is_err());
        // A program over the size limit is refused as well.
        assert!(compile("(((a{100}){100}){100}){100}").is_err());
    }

    /// An empty match is nothing to show: `x*` matches the nothing between letters and is left out.
    #[test]
    fn an_empty_match_is_not_a_match() {
        let any = compile("x*").unwrap();
        assert!(occurrences(&any, "abc").is_empty());
        assert_eq!(occurrences(&any, "axxb"), vec![1..3]);
    }

    /// Each match becomes a span of columns, and the row the person chose has its matches marked as the selected ones.
    #[test]
    fn matches_are_found_by_column_and_the_chosen_row_is_selected() {
        let rows = vec![row("no hit"), row("a1 b22 c333"), row("again 7")];
        let digits = compile(r"\d+").unwrap();
        let all = spans(&rows, &digits, 100, None);
        let at: Vec<_> = all
            .iter()
            .map(|span| (span.row, span.start, span.end, span.selected))
            .collect();
        assert_eq!(
            at,
            vec![
                (1, 1, 1, false),
                (1, 4, 5, false),
                (1, 8, 10, false),
                (2, 6, 6, false)
            ]
        );
        // The chosen row is counted from the top of the whole scroll area.
        let chosen = spans(&rows, &digits, 100, Some(101));
        let selected: Vec<_> = chosen.iter().map(|span| span.selected).collect();
        assert_eq!(selected, vec![true, true, true, false]);
        // A chosen row that is not on this screen selects nothing.
        assert!(
            spans(&rows, &digits, 100, Some(5))
                .iter()
                .all(|span| !span.selected)
        );
    }

    /// A wide character is two columns, and a match that ends on one covers both.
    #[test]
    fn a_wide_character_covers_two_columns() {
        // Columns: a=0, \u{65e5}=1..2, \u{672c}=3..4, b=5.
        let rows = vec![row("a\u{65e5}\u{672c}b")];
        let found = spans(&rows, &compile("\u{672c}b").unwrap(), 0, None);
        assert_eq!(
            found
                .iter()
                .map(|span| (span.start, span.end))
                .collect::<Vec<_>>(),
            vec![(3, 5)]
        );
        let only_wide = spans(&rows, &compile("\u{65e5}").unwrap(), 0, None);
        assert_eq!(
            only_wide
                .iter()
                .map(|span| (span.start, span.end))
                .collect::<Vec<_>>(),
            vec![(1, 2)]
        );
    }

    /// The list goes from the last row up and from right to left, as libghostty's, and news is told once.
    #[test]
    fn the_screen_lists_its_matches_from_the_last_row_up() {
        let digits = compile(r"\d+").unwrap();
        let mut found = ScreenFound::default();
        assert!(!found.progress().complete, "nothing was read yet");
        let rows = vec![row("a1 b22"), row("no hit"), row("again 7")];
        let spans = found.read(&rows, &digits);
        let at: Vec<_> = spans.iter().map(|span| (span.row, span.start)).collect();
        assert_eq!(at, vec![(2, 6), (0, 4), (0, 1)]);
        assert!(found.progress().complete && found.progress().total == 3);
        assert!(found.take_news() && !found.take_news());
        let lines = found.lines(1, 5);
        assert_eq!(lines.len(), 2);
        assert_eq!((lines[0].index, lines[0].text.as_str()), (1, "a1 b22"));
        // The same rows again are no news; a screen without a match is.
        found.read(&rows, &digits);
        assert!(!found.take_news());
        found.read(&[row("no hit")], &digits);
        assert!(found.take_news() && found.progress().total == 0);
        // The first read is news even without a match: the search is over.
        let mut none = ScreenFound::default();
        none.read(&[row("no hit")], &digits);
        assert!(none.take_news());
    }

    /// The match the person went to stays the selected one while the program scrolls or writes its line anew.
    #[test]
    fn the_selected_match_is_followed_when_the_screen_changes() {
        let digits = compile(r"\d+").unwrap();
        let mut found = ScreenFound::default();
        assert!(!found.navigate(false) && !found.select(0));
        found.read(&[row("same 1"), row("same 1"), row("time 5")], &digits);
        // The first step picks the newest match; older ones follow, and the list goes round.
        assert!(found.navigate(false));
        assert_eq!(found.progress().selected, Some(0));
        assert!(found.navigate(true));
        assert_eq!(found.progress().selected, Some(2));
        assert!(found.select(1) && !found.select(3));
        // Scrolled up by one row: of two equal lines the nearer one is it.
        let spans = found.read(&[row("same 1"), row("time 5"), row("new 9")], &digits);
        assert_eq!(found.progress().selected, Some(2));
        assert_eq!(spans.iter().filter(|span| span.selected).count(), 1);
        // A line that is written anew keeps the match at its place.
        assert!(found.select(1));
        found.read(&[row("same 1"), row("time 6"), row("new 9")], &digits);
        assert_eq!(found.progress().selected, Some(1));
        // Gone: nothing is selected, and the next step starts from the newest again.
        found.read(&[row("same 1"), row("no hit"), row("new 9")], &digits);
        assert_eq!(found.progress().selected, None);
        assert!(found.navigate(false));
        assert_eq!(found.progress().selected, Some(0));
    }

    /// Blank cells in the middle of a row are spaces; those at the end are not text at all.
    #[test]
    fn blank_cells_at_the_end_are_not_text() {
        let rows = vec![row("a\u{0}\u{0}b\u{0}\u{0}\u{0}\u{0}")];
        let spaces = compile(r"\s+").unwrap();
        let found = spans(&rows, &spaces, 0, None);
        assert_eq!(
            found
                .iter()
                .map(|span| (span.start, span.end))
                .collect::<Vec<_>>(),
            vec![(1, 2)]
        );
        // The end of the row is the end of the text.
        assert!(spans(&rows, &compile(r"b$").unwrap(), 0, None).len() == 1);
        // A row with nothing in it has no matches whatever the pattern.
        assert!(spans(&[row("\u{0}\u{0}\u{0}")], &compile(".*").unwrap(), 0, None).is_empty());
    }
}
