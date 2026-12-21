//! The terminal view's way to a backend's stored history: the rows one window of the view needs, read through the library's
//! paged history calls (`Terminals::history_info` and `Terminals::history`, the backend's `PagedHistory` ability) and turned
//! into the text a terminal prints, so that the view can hold them in a second screen state and draw them like any screen.
//!
//! The view (`dogr_term::view`) knows only [`HistorySource`]; this module is what the window gives it for a terminal whose
//! connection can page its history. The window never asks by the name of a backend: [`can_page`] reads the ability.
//! This module has no GPUI code, so the conversion and the error rules are unit tested without a window.
// TEST:history_io::tests (this file)
use crate::backend::Handle;
use dogr_shell::commands::{CommandName, Terminals};
use dogr_shell::live::Terminal;
use dogr_shell::{
    ActionRequired, CallOptions, CancelToken, Capability, Error, ErrorKind, HistoryAnchor,
    HistoryAround, HistoryColor, HistoryCursor, HistoryFetch, HistoryMetrics, HistoryPage,
    HistoryRange, HistorySearch, HistorySearchPage, HistoryState, HistoryStyle, HistoryTarget,
    Size, Underline,
};
use dogr_term::history::{
    Cancel, Cursor, Failure, HistorySelection, HistorySource, Hit, Query, RowAnchor, SearchPage,
    Window,
};
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// How often the watcher of a search call looks at the view's flag; a cancelled search stops within this time.
const CANCEL_POLL: Duration = Duration::from_millis(20);

/// Whether a connection can page the stored history of its terminals.
///
/// # Parameters
/// - `terminals`: the connection's terminal commands.
///
/// # Returns
/// `true` when the backend answers the `history` call (it declares the ability and runs with stored history on).
// TEST:the live check on a scratch dogr-backend (docs/design.md, "How the desktop should use the history")
pub fn can_page(terminals: &dyn Terminals) -> bool {
    terminals.supports(CommandName::HistoryInfo) && terminals.supports(CommandName::History)
}

/// The stored history of one terminal, read through its connection.
pub struct HistoryRead {
    /// The terminal's connection.
    handle: Handle,
    /// The terminal, as its backend addresses it.
    terminal: Terminal,
}

impl HistoryRead {
    /// A source for one terminal.
    ///
    /// # Parameters
    /// - `handle`: the terminal's connection.
    /// - `terminal`: the terminal, as its backend addresses it.
    ///
    /// # Returns
    /// The source; it asks nothing until the view does.
    pub fn new(handle: Handle, terminal: Terminal) -> Self {
        Self { handle, terminal }
    }
}

impl HistorySource for HistoryRead {
    // TEST:history_io::tests[the_rows_are_counted_when_the_backend_has_counted_them, a_count_in_progress_is_asked_again, a_terminal_without_stored_history_is_unavailable]
    fn counts(&self, cols: u16, rows: u16) -> Result<u64, Failure> {
        let metrics = self
            .handle
            .history_info(&self.terminal, Size { cols, rows }, CallOptions::default())
            .map_err(failure_of)?;
        count_of(&metrics)
    }

    // TEST:history_io::tests[a_page_becomes_a_window_with_its_row_numbers]
    fn window(&self, cols: u16, rows: u16, centre: u64, limit: u32) -> Result<Window, Failure> {
        let fetch = HistoryFetch {
            target: HistoryTarget::Around(HistoryAround::VisualRow(centre)),
            limit: Some(limit),
        };
        let page = self
            .handle
            .history(
                &self.terminal,
                Size { cols, rows },
                &fetch,
                CallOptions::default(),
            )
            .map_err(failure_of)?;
        window_of(&page)
    }

    // TEST:history_io::tests[a_search_asks_for_the_width_and_the_place_it_goes_on_from]
    fn can_search(&self) -> bool {
        self.handle.supports(CommandName::HistorySearch)
    }
    // TEST:history_io::tests[a_search_reads_a_pattern_only_when_it_is_asked_to]; the ability itself is checked against a scratch dogr-backend
    fn can_regex_search(&self) -> bool {
        // A backend that does not declare the ability would look for the pattern's own characters (and the library
        // refuses the call before it sends anything), so the window does not offer the switch to one.
        self.can_search() && self.handle.info().supports(Capability::RegexSearch)
    }

    fn can_copy(&self) -> bool {
        self.handle.supports(CommandName::HistoryCopy)
    }

    // TEST:history_io::tests[a_selection_is_asked_from_the_backend_as_a_range, a_refused_copy_is_too_big]
    fn copy(&self, cols: u16, selection: &HistorySelection) -> Result<String, Failure> {
        self.handle
            .history_copy(
                &self.terminal,
                cols,
                &range_of(selection),
                CallOptions::default(),
            )
            .map_err(copy_failure_of)
    }

    // TEST:history_io::tests[the_ends_of_the_history_are_its_oldest_and_its_newest_rows]
    fn ends(&self, cols: u16, rows: u16) -> Result<(RowAnchor, RowAnchor), Failure> {
        let size = Size { cols, rows };
        let metrics = self
            .handle
            .history_info(&self.terminal, size, CallOptions::default())
            .map_err(failure_of)?;
        // The newest rows: the last of them is the end of the history.
        let fetch = HistoryFetch {
            target: HistoryTarget::newest(),
            limit: Some(1),
        };
        let page = self
            .handle
            .history(&self.terminal, size, &fetch, CallOptions::default())
            .map_err(failure_of)?;
        ends_of(&metrics, &page)
    }

    // TEST:history_io::tests[a_search_page_keeps_the_hits_with_rows_and_the_place_to_go_on_from, a_cancelled_call_is_not_a_failure]
    fn search(
        &self,
        query: Query<'_>,
        cols: u16,
        before: Option<Cursor>,
        limit: u32,
        cancel: &Cancel,
    ) -> Result<SearchPage, Failure> {
        let request = search_request(query, cols, before, limit);
        // The library stops a call through its own token; the view's flag is a different type, so a short-lived thread
        // copies the one into the other while the call runs. The scope joins it before this function returns.
        let token = CancelToken::new();
        let finished = AtomicBool::new(false);
        let result = std::thread::scope(|scope| {
            scope.spawn(|| {
                while !finished.load(Ordering::SeqCst) {
                    if cancel.is_cancelled() {
                        token.cancel();
                        break;
                    }
                    std::thread::sleep(CANCEL_POLL);
                }
            });
            let result = self.handle.history_search(
                &self.terminal,
                &request,
                CallOptions::default().with_cancel(token.clone()),
            );
            finished.store(true, Ordering::SeqCst);
            result
        });
        result.map(|page| page_of(&page)).map_err(failure_of)
    }
}

/// The request for one page of a search.
///
/// # Parameters
/// - `query`: what to find, and whether the text is a regular expression.
/// - `cols`: the width the rows of the hits are counted at (the grid the view shows).
/// - `before`: where the last page ended; `None` starts at the newest line.
/// - `limit`: how many matches at most.
///
/// # Returns
/// The request; the backend reads the whole range it is allowed to, so the window of lines is not limited here.
// TEST:history_io::tests[a_search_asks_for_the_width_and_the_place_it_goes_on_from, a_search_reads_a_pattern_only_when_it_is_asked_to]
fn search_request(
    query: Query<'_>,
    cols: u16,
    before: Option<Cursor>,
    limit: u32,
) -> HistorySearch {
    HistorySearch {
        query: query.text.to_owned(),
        regex: query.regex,
        before: before.map(|cursor| HistoryCursor {
            seq: cursor.seq,
            byte_offset: cursor.byte_offset,
        }),
        cols: Some(cols),
        limit: Some(limit),
        scan_lines: None,
    }
}

/// Makes the view's page out of the backend's answer.
///
/// # Parameters
/// - `page`: what one search call found.
///
/// # Returns
/// The hits that say which row they are on (a hit the backend could not place is left out: the view could not go to it),
/// and the place to go on from. A page that has no place to go on from is the last one, whatever its `done` says.
// TEST:history_io::tests[a_search_page_keeps_the_hits_with_rows_and_the_place_to_go_on_from]
fn page_of(page: &HistorySearchPage) -> SearchPage {
    let hits = page
        .items
        .iter()
        .filter_map(|hit| {
            hit.visual_row.map(|row| Hit {
                row,
                text: hit.preview.clone(),
            })
        })
        .collect();
    let next = page.next_before.map(|cursor| Cursor {
        seq: cursor.seq,
        byte_offset: cursor.byte_offset,
    });
    SearchPage {
        hits,
        done: page.done || next.is_none(),
        next,
    }
}

/// What the backend's count says to the view.
///
/// # Parameters
/// - `metrics`: the backend's answer to the question how many rows the history has at this width.
///
/// # Returns
/// The number of rows when they are counted; otherwise why not (`Building`: ask again soon; `Unavailable`: no stored history
/// for this terminal; `Failed`: a full-screen program is up and the rows come back when it ends).
// TEST:history_io::tests[the_rows_are_counted_when_the_backend_has_counted_them, a_count_in_progress_is_asked_again, a_terminal_without_stored_history_is_unavailable, alt_screen_counts_fail_even_when_primary_rows_are_reported]
fn count_of(metrics: &HistoryMetrics) -> Result<u64, Failure> {
    if metrics.state == HistoryState::Disabled {
        return Err(Failure::Unavailable);
    }
    // A full-screen program is up: nothing of the alternate screen is stored, although the backend still reports
    // the hidden primary screen's counted rows. Checking this before `counted()` stops callers from searching or
    // paging the hidden primary history while the alternate screen is on show.
    if metrics.alt_screen {
        return Err(Failure::Failed("a full-screen program is up".to_owned()));
    }
    if metrics.counted() {
        return Ok(metrics.total_visual_rows.unwrap_or(0));
    }
    match metrics.state {
        HistoryState::Building => Err(Failure::Building),
        _ => Err(Failure::Unavailable),
    }
}

/// What a failed call means to the view.
///
/// # Parameters
/// - `error`: the library's error.
///
/// # Returns
/// `Unavailable` when the backend cannot do this for the terminal (the view then leaves the scroll-back to the live
/// screen), otherwise `Failed` with the words for the log.
// TEST:history_io::tests[an_unsupported_call_is_unavailable_and_another_failure_is_not]
fn failure_of(error: Error) -> Failure {
    match error.kind {
        ErrorKind::Unsupported => Failure::Unavailable,
        // The view asked for it itself (a newer search took the place of this one).
        ErrorKind::Cancelled => Failure::Cancelled,
        _ => Failure::Failed(error.to_string()),
    }
}

/// What a failed copy means to the view: a refusal of the request (the text is over the backend's limit of 8 MB, the
/// only way a copy of anchors the backend cuts to what it stores can be invalid) is `TooBig`; any other failure is read as
/// in [`failure_of`].
///
/// # Parameters
/// - `error`: the library's error.
// TEST:history_io::tests[a_refused_copy_is_too_big]
fn copy_failure_of(error: Error) -> Failure {
    if error.kind == ErrorKind::Protocol
        && matches!(error.action, Some(ActionRequired::InvalidInput))
    {
        return Failure::TooBig;
    }
    failure_of(error)
}

/// The backend's terms for a selection of the view.
///
/// # Parameters
/// - `selection`: the selection; its ends may be the wrong way round (the backend swaps them).
// TEST:history_io::tests[a_selection_is_asked_from_the_backend_as_a_range]
fn range_of(selection: &HistorySelection) -> HistoryRange {
    let anchor = |at: RowAnchor| HistoryAnchor {
        seq: at.seq,
        sub_wrap: at.sub_wrap,
    };
    HistoryRange {
        start: anchor(selection.start.anchor),
        start_col: selection.start.col,
        end: anchor(selection.end.anchor),
        end_col: selection.end.col,
    }
}

/// The oldest and the newest row of the stored history.
///
/// # Parameters
/// - `metrics`: what the backend counts (its first readable line).
/// - `page`: the newest row.
///
/// # Returns
/// The first row of the first readable line, and the newest row's anchor; `Unavailable` when the history is empty,
/// or `Failed` when the alternate screen is up (nothing of it is in the stored history).
// TEST:history_io::tests[the_ends_of_the_history_are_its_oldest_and_its_newest_rows, alt_screen_counts_fail_even_when_primary_rows_are_reported]
fn ends_of(
    metrics: &HistoryMetrics,
    page: &HistoryPage,
) -> Result<(RowAnchor, RowAnchor), Failure> {
    if metrics.alt_screen {
        return Err(Failure::Failed("a full-screen program is up".to_owned()));
    }
    let newest = page
        .tail_anchor
        .or_else(|| page.rows.last().map(|row| row.anchor()))
        .ok_or(Failure::Unavailable)?;
    Ok((
        RowAnchor {
            seq: metrics.base_seq,
            sub_wrap: 0,
        },
        RowAnchor {
            seq: newest.seq,
            sub_wrap: newest.sub_wrap,
        },
    ))
}

/// The anchors of the rows of a page.
///
/// # Parameters
/// - `page`: the rows the backend sent.
fn anchors_of(page: &HistoryPage) -> Vec<RowAnchor> {
    page.rows
        .iter()
        .map(|row| RowAnchor {
            seq: row.seq,
            sub_wrap: row.sub_wrap,
        })
        .collect()
}

/// Makes the view's window out of a page.
///
/// # Parameters
/// - `page`: the rows the backend sent, with their numbers.
///
/// # Returns
/// The window, or `Building` for a page that has rows and no numbers (the width is not counted yet).
// TEST:history_io::tests[a_page_becomes_a_window_with_its_row_numbers, a_page_without_numbers_is_not_counted_yet]
pub fn window_of(page: &HistoryPage) -> Result<Window, Failure> {
    let total = page.total_visual_rows;
    let first = page.first_visual_row;
    if page.rows.is_empty() {
        return Ok(Window {
            first: 0,
            count: 0,
            total: total.unwrap_or(0),
            bytes: Vec::new(),
            more_before: page.has_more_before,
            more_after: page.has_more_after,
            anchors: Vec::new(),
        });
    }
    let (Some(first), Some(total)) = (first, total) else {
        return Err(Failure::Building);
    };
    Ok(Window {
        first,
        count: page.rows.len() as u64,
        total,
        bytes: terminal_text(page).into_bytes(),
        more_before: page.has_more_before,
        more_after: page.has_more_after,
        anchors: anchors_of(page),
    })
}

/// Writes the rows of a page as the text a terminal prints.
///
/// Every run starts with a full reset and its own attributes, so a run never depends on the one before it. A row ends with
/// a reset and a line feed, except a row the width cut out of a longer line: the next row goes on in the same line, so
/// the screen state that reads this text wraps it again by itself and a selection copies the line without a break in it.
/// Control characters in the text and in a link are dropped, so nothing in a page can steer the screen state.
///
/// # Parameters
/// - `page`: the rows, with the styles and links they point to.
///
/// # Returns
/// The text, with no line feed after the last row.
// TEST:history_io::tests[a_row_is_text_with_its_style, a_cut_line_is_not_broken_where_the_width_cut_it, a_link_wraps_its_text, a_control_character_is_dropped]
pub fn terminal_text(page: &HistoryPage) -> String {
    let mut out = String::new();
    let last = page.rows.len().saturating_sub(1);
    for (index, row) in page.rows.iter().enumerate() {
        for run in &row.runs {
            let text: String = run.text.chars().filter(|c| !is_control(*c)).collect();
            if text.is_empty() {
                continue;
            }
            match page.styles.get(run.style as usize) {
                Some(style) => out.push_str(&sgr(style)),
                None => out.push_str("\x1b[0m"),
            }
            let link = run
                .link
                .and_then(|i| page.links.get(i as usize))
                .map(|url| url.chars().filter(|c| !is_control(*c)).collect::<String>())
                .filter(|url| !url.is_empty());
            if let Some(url) = &link {
                let _ = write!(out, "\x1b]8;;{url}\x1b\\");
            }
            out.push_str(&text);
            if link.is_some() {
                out.push_str("\x1b]8;;\x1b\\");
            }
        }
        if index != last && !row.wrapped_next {
            out.push_str("\x1b[0m\r\n");
        }
    }
    out
}

/// Whether a character must not reach the screen state: the C0 and C1 controls and DEL.
///
/// # Parameters
/// - `c`: the character.
///
/// # Returns
/// `true` for a control character.
fn is_control(c: char) -> bool {
    c.is_control()
}

/// The escape sequence that gives the following text a style, whatever came before.
///
/// # Parameters
/// - `style`: the style of a run.
///
/// # Returns
/// A select-graphic-rendition sequence that starts with a reset.
// TEST:history_io::tests[a_row_is_text_with_its_style]
fn sgr(style: &HistoryStyle) -> String {
    let mut out = String::from("\x1b[0");
    let flags = [
        (HistoryStyle::BOLD, "1"),
        (HistoryStyle::FAINT, "2"),
        (HistoryStyle::ITALIC, "3"),
        (HistoryStyle::BLINK, "5"),
        (HistoryStyle::INVERSE, "7"),
        (HistoryStyle::INVISIBLE, "8"),
        (HistoryStyle::STRIKETHROUGH, "9"),
        (HistoryStyle::OVERLINE, "53"),
    ];
    for (bit, code) in flags {
        if style.has(bit) {
            out.push(';');
            out.push_str(code);
        }
    }
    // The underline shapes are sub-parameters of 4 (`4:3` is a wavy line); a shape this window does not know is a plain one.
    match style.underline() {
        Underline::None => {}
        Underline::Single | Underline::Other(_) => out.push_str(";4:1"),
        Underline::Double => out.push_str(";4:2"),
        Underline::Curly => out.push_str(";4:3"),
        Underline::Dotted => out.push_str(";4:4"),
        Underline::Dashed => out.push_str(";4:5"),
        _ => out.push_str(";4:1"),
    }
    color(&mut out, 38, Some(style.fg));
    color(&mut out, 48, style.bg);
    color(&mut out, 58, style.uc);
    out.push('m');
    out
}

/// Appends the parameters of one colour.
///
/// # Parameters
/// - `out`: the sequence being written (without its final letter).
/// - `base`: 38 for the text, 48 for the background, 58 for the underline.
/// - `color`: the colour; `None` and the default colour add nothing (the reset at the start already set it).
fn color(out: &mut String, base: u8, color: Option<HistoryColor>) {
    match color {
        Some(HistoryColor::Ansi(n)) => {
            let _ = write!(out, ";{base};5;{n}");
        }
        Some(HistoryColor::Rgb([r, g, b])) => {
            let _ = write!(out, ";{base};2;{r};{g};{b}");
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dogr_shell::{HistoryRow, HistoryRun};
    use dogr_term::vt::Vt;

    /// A style with the given flags and colours.
    fn style(fg: HistoryColor, bg: Option<HistoryColor>, flags: u16) -> HistoryStyle {
        HistoryStyle {
            fg,
            bg,
            uc: None,
            flags,
        }
    }

    /// A row that ends its line.
    fn row(seq: u64, runs: Vec<HistoryRun>) -> HistoryRow {
        HistoryRow {
            seq,
            sub_wrap: 0,
            wrapped_next: false,
            cells: 0,
            runs,
        }
    }

    /// A run of text in the style with this index.
    fn run(text: &str, style: u32) -> HistoryRun {
        HistoryRun {
            text: text.to_owned(),
            style,
            link: None,
        }
    }

    /// A page of rows with one plain style.
    fn page(rows: Vec<HistoryRow>) -> HistoryPage {
        HistoryPage {
            rows,
            styles: vec![style(HistoryColor::Default, None, 0)],
            links: Vec::new(),
            clamped: false,
            has_more_before: false,
            has_more_after: false,
            head_anchor: None,
            tail_anchor: None,
            first_visual_row: Some(10),
            total_visual_rows: Some(100),
            live_start_seq: 0,
        }
    }

    /// The text a screen state shows after it has read `text`, everything selected.
    fn shown(text: &str, cols: u16, rows: u16) -> String {
        let mut vt = Vt::new(cols, rows);
        vt.write(text.as_bytes());
        vt.select_all();
        vt.selection_text().unwrap_or_default()
    }

    #[test]
    fn a_page_becomes_a_window_with_its_row_numbers() {
        let page = page(vec![
            row(1, vec![run("one", 0)]),
            row(2, vec![run("two", 0)]),
        ]);
        let window = window_of(&page).unwrap();
        assert_eq!((window.first, window.count, window.total), (10, 2, 100));
        // Each row says which line it is, so that a selection can be kept between two windows.
        assert_eq!(
            window.anchors,
            vec![
                RowAnchor {
                    seq: 1,
                    sub_wrap: 0
                },
                RowAnchor {
                    seq: 2,
                    sub_wrap: 0
                }
            ]
        );
        assert_eq!(
            String::from_utf8(window.bytes).unwrap(),
            "\x1b[0mone\x1b[0m\r\n\x1b[0mtwo"
        );
    }

    #[test]
    fn the_rows_of_a_cut_line_have_their_own_anchors() {
        let mut first = row(5, vec![run("abcdef", 0)]);
        first.wrapped_next = true;
        let mut second = row(5, vec![run("ghi", 0)]);
        second.sub_wrap = 1;
        let window = window_of(&page(vec![first, second])).unwrap();
        assert_eq!(
            window.anchors,
            vec![
                RowAnchor {
                    seq: 5,
                    sub_wrap: 0
                },
                RowAnchor {
                    seq: 5,
                    sub_wrap: 1
                }
            ]
        );
    }

    #[test]
    fn a_selection_is_asked_from_the_backend_as_a_range() {
        let selection = HistorySelection {
            start: dogr_term::history::Spot {
                anchor: RowAnchor {
                    seq: 40,
                    sub_wrap: 2,
                },
                col: 7,
            },
            end: dogr_term::history::Spot {
                anchor: RowAnchor {
                    seq: 12,
                    sub_wrap: 0,
                },
                col: 3,
            },
        };
        // The ends go as they are, the wrong way round included: the backend swaps them.
        assert_eq!(
            range_of(&selection),
            HistoryRange {
                start: HistoryAnchor {
                    seq: 40,
                    sub_wrap: 2
                },
                start_col: 7,
                end: HistoryAnchor {
                    seq: 12,
                    sub_wrap: 0
                },
                end_col: 3,
            }
        );
    }

    #[test]
    fn a_refused_copy_is_too_big() {
        let mut refused = Error::new(ErrorKind::Protocol, "the selection is over 8 MB of text");
        refused.action = Some(ActionRequired::InvalidInput);
        assert_eq!(copy_failure_of(refused), Failure::TooBig);
        // The other failures are read as for every call.
        assert_eq!(
            copy_failure_of(Error::new(ErrorKind::Unsupported, "no copy")),
            Failure::Unavailable
        );
        assert!(matches!(
            copy_failure_of(Error::new(ErrorKind::Timeout, "slow")),
            Failure::Failed(_)
        ));
    }

    #[test]
    fn the_ends_of_the_history_are_its_oldest_and_its_newest_rows() {
        let mut counted = metrics(HistoryState::Ok, Some(500), false);
        counted.base_seq = 31;
        let mut newest = page(vec![row(900, vec![run("last", 0)])]);
        newest.tail_anchor = Some(HistoryAnchor {
            seq: 900,
            sub_wrap: 2,
        });
        // The oldest is the first row of the first readable line; the newest is the page's last row.
        assert_eq!(
            ends_of(&counted, &newest),
            Ok((
                RowAnchor {
                    seq: 31,
                    sub_wrap: 0
                },
                RowAnchor {
                    seq: 900,
                    sub_wrap: 2
                }
            ))
        );
        // Without a tail anchor the last row of the page says it.
        newest.tail_anchor = None;
        assert_eq!(
            ends_of(&counted, &newest).unwrap().1,
            RowAnchor {
                seq: 900,
                sub_wrap: 0
            }
        );
        // An empty history has no ends.
        assert_eq!(
            ends_of(&counted, &page(Vec::new())),
            Err(Failure::Unavailable)
        );
    }

    #[test]
    fn a_page_without_numbers_is_not_counted_yet() {
        let mut page = page(vec![row(1, vec![run("one", 0)])]);
        page.first_visual_row = None;
        assert_eq!(window_of(&page), Err(Failure::Building));
        // An empty page has nothing to number.
        page.rows.clear();
        assert_eq!(window_of(&page).unwrap().count, 0);
    }

    #[test]
    fn a_row_is_text_with_its_style() {
        let mut page = page(vec![row(1, vec![run("hot", 1), run(" plain", 0)])]);
        page.styles.push(HistoryStyle {
            fg: HistoryColor::Rgb([1, 2, 3]),
            bg: Some(HistoryColor::Ansi(4)),
            uc: Some(HistoryColor::Ansi(9)),
            flags: HistoryStyle::BOLD | HistoryStyle::ITALIC | (3 << 8),
        });
        let text = terminal_text(&page);
        assert_eq!(
            text,
            "\x1b[0;1;3;4:3;38;2;1;2;3;48;5;4;58;5;9mhot\x1b[0m plain"
        );
        // The screen state reads it as the plain words.
        assert_eq!(shown(&text, 20, 2), "hot plain");
    }

    #[test]
    fn a_cut_line_is_not_broken_where_the_width_cut_it() {
        let mut first = row(1, vec![run("abcdef", 0)]);
        first.wrapped_next = true;
        let mut second = row(1, vec![run("ghi", 0)]);
        second.sub_wrap = 1;
        let page = page(vec![first, second, row(2, vec![run("next", 0)])]);
        let text = terminal_text(&page);
        // Six columns: the first row fills the line, the second goes on in the same line, the third is a line of its own.
        assert_eq!(shown(&text, 6, 4), "abcdefghi\nnext");
    }

    #[test]
    fn a_link_wraps_its_text() {
        let mut page = page(vec![row(
            1,
            vec![HistoryRun {
                text: "site".to_owned(),
                style: 0,
                link: Some(0),
            }],
        )]);
        page.links.push("https://example.com/a\x07b".to_owned());
        assert_eq!(
            terminal_text(&page),
            "\x1b[0m\x1b]8;;https://example.com/ab\x1b\\site\x1b]8;;\x1b\\"
        );
    }

    #[test]
    fn a_control_character_is_dropped() {
        let page = page(vec![row(1, vec![run("a\x1b[31mb\u{9b}c\x7fd", 0)])]);
        assert_eq!(terminal_text(&page), "\x1b[0ma[31mbcd");
    }

    /// What the backend says about the count of a width.
    fn metrics(state: HistoryState, total: Option<u64>, alt_screen: bool) -> HistoryMetrics {
        HistoryMetrics {
            alt_screen,
            base_seq: 0,
            live_start_seq: 0,
            progress: None,
            state,
            total_visual_rows: total,
        }
    }

    #[test]
    fn the_rows_are_counted_when_the_backend_has_counted_them() {
        assert_eq!(
            count_of(&metrics(HistoryState::Ok, Some(500), false)),
            Ok(500)
        );
        assert_eq!(count_of(&metrics(HistoryState::Gap, Some(7), false)), Ok(7));
    }

    #[test]
    fn a_count_in_progress_is_asked_again() {
        assert_eq!(
            count_of(&metrics(HistoryState::Building, None, false)),
            Err(Failure::Building)
        );
    }

    #[test]
    fn a_terminal_without_stored_history_is_unavailable() {
        assert_eq!(
            count_of(&metrics(HistoryState::Disabled, None, false)),
            Err(Failure::Unavailable)
        );
        assert_eq!(
            count_of(&metrics(HistoryState::Unknown, None, false)),
            Err(Failure::Unavailable)
        );
        // A full-screen program is a pause, not the end of the history.
        assert!(matches!(
            count_of(&metrics(HistoryState::Ok, None, true)),
            Err(Failure::Failed(_))
        ));
    }

    #[test]
    fn alt_screen_counts_fail_even_when_primary_rows_are_reported() {
        // dogr-backend still reports the hidden primary screen's counted rows while a full-screen program is up.
        assert!(matches!(
            count_of(&metrics(HistoryState::Ok, Some(500), true)),
            Err(Failure::Failed(_))
        ));
        assert!(matches!(
            count_of(&metrics(HistoryState::Gap, Some(7), true)),
            Err(Failure::Failed(_))
        ));
        assert!(matches!(
            count_of(&metrics(HistoryState::Building, None, true)),
            Err(Failure::Failed(_))
        ));
        // A permanently disabled history stays unavailable even on the alternate screen.
        assert_eq!(
            count_of(&metrics(HistoryState::Disabled, None, true)),
            Err(Failure::Unavailable)
        );
        // Select-all ends must refuse the hidden primary history while the alternate screen is up.
        let mut alt = metrics(HistoryState::Ok, Some(500), true);
        alt.base_seq = 1;
        let newest = page(vec![row(10, vec![run("primary", 0)])]);
        assert!(matches!(ends_of(&alt, &newest), Err(Failure::Failed(_))));
    }

    #[test]
    fn an_unsupported_call_is_unavailable_and_another_failure_is_not() {
        assert_eq!(
            failure_of(Error::new(ErrorKind::Unsupported, "no history")),
            Failure::Unavailable
        );
        assert!(matches!(
            failure_of(Error::new(ErrorKind::Timeout, "slow")),
            Failure::Failed(_)
        ));
    }

    #[test]
    fn a_cancelled_call_is_not_a_failure() {
        assert_eq!(
            failure_of(Error::new(ErrorKind::Cancelled, "stopped")),
            Failure::Cancelled
        );
    }

    /// A match the backend placed at a row of the scrollbar's numbering.
    fn hit(seq: u64, row: Option<u64>, preview: &str) -> dogr_shell::HistoryHit {
        dogr_shell::HistoryHit {
            seq,
            byte_start: 0,
            byte_end: 1,
            preview: preview.to_owned(),
            preview_start: 0,
            preview_end: 1,
            sub_wrap: None,
            visual_row: row,
        }
    }

    #[test]
    fn a_search_asks_for_the_width_and_the_place_it_goes_on_from() {
        let request = search_request(
            Query::literal("needle"),
            90,
            Some(Cursor {
                seq: 7,
                byte_offset: 3,
            }),
            200,
        );
        assert_eq!(request.query, "needle");
        assert_eq!(request.cols, Some(90));
        assert_eq!(request.limit, Some(200));
        assert_eq!(
            request.before,
            Some(HistoryCursor {
                seq: 7,
                byte_offset: 3
            })
        );
        assert_eq!(request.scan_lines, None);
        // The first call starts at the newest line.
        assert_eq!(
            search_request(Query::literal("a"), 80, None, 10).before,
            None
        );
    }

    /// The way the text is read goes into the request as typed: a pattern is marked as one, a literal is not.
    #[test]
    fn a_search_reads_a_pattern_only_when_it_is_asked_to() {
        let plain = search_request(Query::literal("a.c"), 80, None, 10);
        assert!(!plain.regex);
        assert_eq!(plain.query, "a.c");
        let pattern = search_request(Query::pattern("a.c|\\d+"), 80, None, 10);
        assert!(pattern.regex);
        assert_eq!(pattern.query, "a.c|\\d+");
    }

    #[test]
    fn a_search_page_keeps_the_hits_with_rows_and_the_place_to_go_on_from() {
        let page = HistorySearchPage {
            items: vec![
                hit(9, Some(40), "one"),
                hit(8, None, "lost"),
                hit(7, Some(30), "two"),
            ],
            done: false,
            next_before: Some(HistoryCursor {
                seq: 7,
                byte_offset: 0,
            }),
            found: None,
            scanned_lines: 3,
        };
        let page = page_of(&page);
        // The hit without a row is left out.
        assert_eq!(
            page.hits,
            vec![
                Hit {
                    row: 40,
                    text: "one".to_owned()
                },
                Hit {
                    row: 30,
                    text: "two".to_owned()
                }
            ]
        );
        assert!(!page.done);
        assert_eq!(
            page.next,
            Some(Cursor {
                seq: 7,
                byte_offset: 0
            })
        );
        // No place to go on from ends the search, whatever the page says.
        let last = HistorySearchPage {
            items: Vec::new(),
            done: false,
            next_before: None,
            found: None,
            scanned_lines: 0,
        };
        assert!(page_of(&last).done);
    }
}
